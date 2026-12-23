//! 个人词典与纠错学习存储：
//! - dictionary-v2.json：前端分拣页确认的词条和分拣决定，由前端同步过来。
//! - learned.json：纠错学习产生的待确认建议和已学到的词（规则见 docs/decisions.md「学词」）。
//! - vocab.json：内置别名和中文语境词组。第一次启动时按程序自带的默认值写一份，之后以它为准，手改后重启生效。
//! - 别名匹配器：按首字符建哈希索引（O(N) 而非 O(N×M)），拉丁整词不分大小写、空格/连字符/下划线可有可无、中文按子串、同位置取最长。
//! - 读音/音近候选检索（candidates_for）：为没有词表提示的 Cohere 识别原文召回词典中读音/拼写相近的术语，作为 `<terms>` 交给云端整理结合上下文纠正。

use std::collections::HashMap;
use std::sync::{OnceLock, RwLock};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

pub use valley_text::dict::{AliasEntry, ContextGroup, Dict, LearnedEntry, LearnedStore, Matcher, PreviewPart, Suggestion, Vocab};
pub use valley_text::phonetic::{levenshtein_ascii, norm_key, phonetic_skeleton};

// ------------------------------------------------------------------ 全局状态与持久化

fn now_iso() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
        + 8 * 3600;
    let days = secs.div_euclid(86400);
    let rem = secs.rem_euclid(86400);
    let hh = rem / 3600;
    let mm = (rem % 3600) / 60;
    let z = days + 719468;
    let era = z.div_euclid(146097);
    let doe = (z - era * 146097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!("{y:04}-{m:02}-{d:02} {hh:02}:{mm:02}")
}

fn now_ms() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

/// 改了就记修改时间和来源（编号只在新建时给）。
fn touch(entry: &mut LearnedEntry) {
    let (owner, device) = crate::config::identity();
    entry.updated = now_ms();
    entry.owner = owner;
    entry.device = device;
}

/// 分拣决定。`stamps` 按词条编号记最后一次改决定的时间和来源（同步用），只由后端写，前端传来的不算。
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Decisions {
    accept: HashMap<String, bool>,
    canonical: HashMap<String, String>,
    #[serde(default)]
    stamps: HashMap<String, Stamp>,
    /// 旧版写过的其它字段原样留着。
    #[serde(flatten)]
    extra: serde_json::Map<String, serde_json::Value>,
}

#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Stamp {
    updated: i64,
    owner: String,
    device: String,
}

impl Stamp {
    fn now() -> Self {
        let (owner, device) = crate::config::identity();
        Self { updated: now_ms(), owner, device }
    }
}

impl Decisions {
    /// 以 `old` 的记录为底，给决定变了的词条记上现在的时间；`fill` 时没有记录的也补上。
    fn restamp(&mut self, old: &Decisions, fill: bool) {
        self.stamps = old.stamps.clone();
        self.extra = old.extra.clone();
        let ids: std::collections::HashSet<&String> = self.accept.keys().chain(self.canonical.keys())
            .chain(old.accept.keys()).chain(old.canonical.keys()).collect();
        for id in ids {
            let changed = self.accept.get(id) != old.accept.get(id) || self.canonical.get(id) != old.canonical.get(id);
            if changed || (fill && !self.stamps.contains_key(id)) {
                self.stamps.insert(id.clone(), Stamp::now());
            }
        }
    }
}

#[derive(Serialize, Deserialize)]
struct DictionaryFile {
    entries: Vec<AliasEntry>,
    decisions: Decisions,
}

struct State {
    decisions: Option<Decisions>,
    load_error: Option<String>,
    base: Vec<AliasEntry>,
    learned: LearnedStore,
    vocab: Vocab,
    dict: Dict,
}

impl Default for State {
    fn default() -> Self {
        let mut st = Self {
            decisions: None, load_error: None, base: Vec::new(),
            learned: LearnedStore::default(), vocab: Vocab::builtin(), dict: Dict::default(),
        };
        st.rebuild();
        st
    }
}

impl State {
    fn rebuild(&mut self) {
        self.dict = Dict::build(&self.base, &self.learned, &self.vocab);
    }
}

static STATE: OnceLock<RwLock<State>> = OnceLock::new();

fn cell() -> &'static RwLock<State> {
    STATE.get_or_init(|| RwLock::new(State::default()))
}

fn read_json<T: serde::de::DeserializeOwned>(name: &str) -> Result<Option<T>, String> {
    match std::fs::read(crate::config::dir().join(name)) {
        Ok(data) => serde_json::from_slice(&data).map(Some).map_err(|e| format!("{name} 格式异常：{e}")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("{name} 读取失败：{e}")),
    }
}

pub fn init() {
    let mut st = cell().write().unwrap();
    let loaded = (|| -> Result<(), String> {
        if let Some(file) = read_json::<DictionaryFile>("dictionary-v2.json")? {
            st.base = file.entries;
            st.decisions = Some(file.decisions);
        }
        st.learned = read_json("learned.json")?.unwrap_or_default();
        st.vocab = read_json("vocab.json")?.unwrap_or_else(Vocab::builtin);
        Ok(())
    })();
    st.load_error = loaded.err();
    st.rebuild();
}

/// 正式版启动时调用（在 `config::ensure_identity` 之后、`init` 之前）：
/// 数据目录里还没有 vocab.json 就按程序自带的默认值写一份；learned.json 里旧格式的词、dictionary-v2.json 里没有记录的分拣决定补上修改时间和来源。
/// 不放进 `init`：黄金回放也调 `init`，不能往词典快照目录里写文件。
pub fn prepare_files() -> Result<(), String> {
    if !crate::config::dir().join("vocab.json").exists() {
        replace_json("vocab.json", &Vocab::builtin())?;
    }
    if let Some(mut file) = read_json::<DictionaryFile>("dictionary-v2.json")? {
        let old = file.decisions.clone();
        file.decisions.restamp(&old, true);
        if file.decisions != old {
            replace_json("dictionary-v2.json", &file)?;
        }
    }
    let Some(mut store) = read_json::<LearnedStore>("learned.json")? else { return Ok(()) };
    let mut changed = false;
    for entry in store.learned.iter_mut().filter(|l| l.id.is_empty() || l.updated == 0) {
        if entry.id.is_empty() {
            entry.id = crate::config::new_id();
        }
        touch(entry);
        changed = true;
    }
    if changed {
        replace_json("learned.json", &store)?;
    }
    Ok(())
}

// All writers hold STATE's write lock. Publish the in-memory version only
// after the file in the same directory has been flushed and replaced.
fn replace_json(name: &str, value: &impl Serialize) -> Result<(), String> {
    use std::io::Write;
    let dest = crate::config::dir().join(name);
    let temp = dest.with_extension("json.tmp");
    let bytes = serde_json::to_vec_pretty(value).map_err(|e| e.to_string())?;
    let write = || -> std::io::Result<()> {
        let mut file = std::fs::File::create(&temp)?;
        file.write_all(&bytes)?;
        file.sync_all()?;
        drop(file);
        std::fs::rename(&temp, &dest)
    };
    write().map_err(|e| format!("无法保存 {name}：{e}"))
}

impl State {
    fn ensure_loaded(&self) -> Result<(), String> {
        match &self.load_error {
            Some(e) => Err(e.clone()),
            None => Ok(()),
        }
    }

    fn commit_learned(&mut self, next: LearnedStore) -> Result<(), String> {
        self.ensure_loaded()?;
        replace_json("learned.json", &next)?;
        let changed = self.learned.learned != next.learned;
        self.learned = next;
        // 学到的词变了才重建匹配器；待确认建议每次都同步，整理时的 <terms> 要马上用上。
        if changed { self.rebuild(); } else { self.dict.set_suggestions(self.learned.suggestions.clone()); }
        Ok(())
    }
}

pub fn get_decisions() -> Result<Option<Decisions>, String> {
    let st = cell().read().unwrap();
    st.ensure_loaded()?;
    Ok(st.decisions.clone())
}

pub fn set_dictionary(entries: Vec<AliasEntry>, mut decisions: Decisions) -> Result<(), String> {
    let mut st = cell().write().unwrap();
    st.ensure_loaded()?;
    decisions.restamp(&st.decisions.clone().unwrap_or_default(), false);
    if st.base == entries && st.decisions.as_ref() == Some(&decisions) {
        return Ok(());
    }
    let file = DictionaryFile { entries, decisions };
    replace_json("dictionary-v2.json", &file)?;
    st.decisions = Some(file.decisions);
    // 忽略一个原本就未启用的待分拣词时，只保存决定，不重建索引。
    if st.base != file.entries {
        st.base = file.entries;
        st.rebuild();
    }
    Ok(())
}

/// 用当前词典算一次（读锁，别在里面做慢事，比如网络请求）。
pub fn with<R>(f: impl FnOnce(&Dict) -> R) -> R {
    f(&cell().read().unwrap().dict)
}

pub fn apply(text: &str) -> (String, Vec<String>) {
    cell().read().unwrap().dict.apply(text)
}

pub fn candidates_for(text: &str, max_terms: usize) -> Vec<String> {
    cell().read().unwrap().dict.candidates_for(text, max_terms)
}

pub fn is_canonical(word: &str) -> bool {
    cell().read().unwrap().dict.is_canonical(word)
}

/// 词典里（含学到的词）在这段文字里出现过的词。
pub fn terms_in(text: &str) -> Vec<String> {
    cell().read().unwrap().dict.terms_in(text)
}

pub fn preview(text: &str) -> Vec<PreviewPart> {
    cell().read().unwrap().dict.preview(text)
}

pub fn get_learned() -> LearnedStore {
    cell().read().unwrap().learned.clone()
}

pub fn record_correction(wrong: &str, right: &str, app: &str, auto: bool) -> Result<(bool, Option<String>), String> {
    let mut st = cell().write().unwrap();
    let mut next = st.learned.clone();
    let eligible = auto && !st.dict.is_canonical(wrong);
    let changed = note_correction(&mut next, wrong, right, app, eligible);
    if changed.0 {
        st.commit_learned(next)?;
    }
    Ok(changed)
}

fn note_correction(next: &mut LearnedStore, wrong: &str, right: &str, app: &str, auto: bool) -> (bool, Option<String>) {
    let wrong = wrong.trim();
    let right = right.trim();
    let wk = norm_key(wrong);
    let rk = norm_key(right);
    if wk.is_empty() || rk.is_empty() || wrong == right {
        return (false, None);
    }
    if next.learned.iter().any(|l| !l.deleted && l.canonical == right &&
        (norm_key(&l.canonical) == wk || l.aliases.iter().any(|a| norm_key(a) == wk))) {
        return (false, None);
    }
    let ts = now_iso();
    let pos = next.suggestions.iter().position(|s| norm_key(&s.wrong) == wk && norm_key(&s.right) == rk);
    let count = pos.map(|i| next.suggestions.remove(i).count.saturating_add(1)).unwrap_or(1);
    // 用户 2026-12-15 定：多字词第一次改就生效（带撤销提示）。单字、虚词等 learn.rs 判为不自动的，仍只进建议。
    if auto {
        promote_into_learned(&mut next.learned, right, wrong, &ts);
        return (true, Some(right.to_owned()));
    }
    next.suggestions.insert(0, Suggestion {
        wrong: wrong.to_owned(), right: right.to_owned(), count, last: ts, app: app.to_owned(),
    });
    next.suggestions.truncate(200);
    (true, None)
}

fn promote_into_learned(list: &mut Vec<LearnedEntry>, canonical: &str, alias: &str, added: &str) {
    let ck = norm_key(canonical);
    let ak = norm_key(alias);
    if let Some(existing) = list.iter_mut().find(|l| norm_key(&l.canonical) == ck) {
        let revive = existing.deleted;
        if revive {
            existing.deleted = false;
            existing.aliases.clear();
            existing.added = added.to_string();
        }
        let add = !ak.is_empty() && !existing.aliases.iter().any(|a| norm_key(a) == ak) && ak != ck;
        if add {
            existing.aliases.push(alias.to_string());
        }
        if revive || add {
            touch(existing);
        }
        return;
    }
    let aliases = if ak.is_empty() || ak == ck { Vec::new() } else { vec![alias.to_string()] };
    let mut entry = LearnedEntry {
        id: crate::config::new_id(),
        canonical: canonical.to_string(),
        aliases,
        added: added.to_string(),
        updated: 0,
        deleted: false,
        owner: String::new(),
        device: String::new(),
    };
    touch(&mut entry);
    list.insert(0, entry);
}

/// 删掉一个学到的词：留空白标记，同步时另一台设备才知道它删了。
fn bury(entry: &mut LearnedEntry) {
    entry.aliases.clear();
    entry.deleted = true;
    touch(entry);
}

pub fn accept_suggestion(wrong: &str, right: &str) -> Result<LearnedStore, String> {
    let wrong = wrong.trim();
    let right = right.trim();
    if right.is_empty() || right.chars().count() > 80 || wrong.chars().count() > 80
        || right.contains(['\n', '\r']) || wrong.contains(['\n', '\r']) {
        return Err("请填写 1–80 字的标准写法，限一行".into());
    }
    let wk = norm_key(wrong);
    let rk = norm_key(right);
    let mut st = cell().write().unwrap();
    let mut next = st.learned.clone();
    next.suggestions.retain(|s| norm_key(&s.wrong) != wk || norm_key(&s.right) != rk);
    if !wk.is_empty() && wk != rk {
        for word in &mut next.learned {
            let before = word.aliases.len();
            word.aliases.retain(|alias| norm_key(alias) != wk);
            if word.aliases.len() != before {
                touch(word);
            }
        }
    }
    promote_into_learned(&mut next.learned, right, wrong, &now_iso());
    st.commit_learned(next)?;
    Ok(st.learned.clone())
}

pub fn dismiss_suggestion(wrong: &str, right: &str) -> Result<LearnedStore, String> {
    let mut st = cell().write().unwrap();
    let mut next = st.learned.clone();
    let (wk, rk) = (norm_key(wrong), norm_key(right));
    next.suggestions.retain(|s| norm_key(&s.wrong) != wk || norm_key(&s.right) != rk);
    st.commit_learned(next)?;
    Ok(st.learned.clone())
}

/// 撤销刚学会的一条：从「正词」的别名里去掉「错词」，正词没有别名了就整条删掉。
pub fn undo_correction(wrong: &str, right: &str) -> Result<LearnedStore, String> {
    let mut st = cell().write().unwrap();
    let mut next = st.learned.clone();
    let (wk, rk) = (norm_key(wrong), norm_key(right));
    for entry in next.learned.iter_mut().filter(|l| !l.deleted && norm_key(&l.canonical) == rk) {
        let before = entry.aliases.len();
        entry.aliases.retain(|a| norm_key(a) != wk);
        if entry.aliases.is_empty() {
            bury(entry);
        } else if entry.aliases.len() != before {
            touch(entry);
        }
    }
    st.commit_learned(next)?;
    Ok(st.learned.clone())
}

pub fn remove_learned(canonical: &str) -> Result<LearnedStore, String> {
    let mut st = cell().write().unwrap();
    let mut next = st.learned.clone();
    let ck = norm_key(canonical);
    for entry in next.learned.iter_mut().filter(|l| !l.deleted && norm_key(&l.canonical) == ck) {
        bury(entry);
    }
    st.commit_learned(next)?;
    Ok(st.learned.clone())
}

fn clean_term(raw: &str, label: &str) -> Result<String, String> {
    let t = raw.trim();
    if t.is_empty() || t.chars().count() > 80 || t.contains(['\n', '\r']) {
        return Err(format!("请填写 1–80 字的{label}，限一行"));
    }
    Ok(t.to_string())
}

fn clean_aliases(canonical: &str, aliases: Vec<String>) -> Result<Vec<String>, String> {
    let ck = norm_key(canonical);
    let mut out = Vec::new();
    for raw in aliases {
        let t = raw.trim();
        if t.is_empty() {
            continue;
        }
        let a = clean_term(t, "别名")?;
        let ak = norm_key(&a);
        if ak != ck && !out.iter().any(|x: &String| norm_key(x) == ak) {
            out.push(a);
        }
    }
    Ok(out)
}

/// 编辑已学词条（标准写法与别名），原子写盘并立刻重建匹配器。
pub fn save_learned_entry(
    canonical: &str,
    aliases: Vec<String>,
    prev_canonical: Option<&str>,
) -> Result<LearnedStore, String> {
    let can = clean_term(canonical, "标准写法")?;
    let clean = clean_aliases(&can, aliases)?;
    let ck = norm_key(&can);
    let pk = prev_canonical.map(norm_key).filter(|k| !k.is_empty());
    let mut st = cell().write().unwrap();
    let mut next = st.learned.clone();
    let target_idx = pk
        .as_deref()
        .and_then(|k| next.learned.iter().position(|l| !l.deleted && norm_key(&l.canonical) == k))
        .or_else(|| next.learned.iter().position(|l| norm_key(&l.canonical) == ck));
    if let Some(idx) = target_idx {
        // 若改名成另一条已存在的词条，先合并再把原词条留墓碑。
        if let Some(dup_idx) = next.learned.iter().position(|l| norm_key(&l.canonical) == ck) {
            if dup_idx != idx {
                let mut merged = clean;
                for a in next.learned[dup_idx].aliases.clone() {
                    let ak = norm_key(&a);
                    if ak != ck && !merged.iter().any(|x| norm_key(x) == ak) {
                        merged.push(a);
                    }
                }
                next.learned[dup_idx].deleted = false;
                next.learned[dup_idx].aliases = merged;
                touch(&mut next.learned[dup_idx]);
                bury(&mut next.learned[idx]);
                st.commit_learned(next)?;
                return Ok(st.learned.clone());
            }
        }
        let entry = &mut next.learned[idx];
        entry.deleted = false;
        entry.canonical = can;
        entry.aliases = clean;
        if entry.id.is_empty() {
            entry.id = crate::config::new_id();
        }
        touch(entry);
    } else {
        let mut entry = LearnedEntry {
            id: crate::config::new_id(),
            canonical: can,
            aliases: clean,
            added: now_iso(),
            updated: 0,
            deleted: false,
            owner: String::new(),
            device: String::new(),
        };
        touch(&mut entry);
        next.learned.insert(0, entry);
    }
    st.commit_learned(next)?;
    Ok(st.learned.clone())
}

/// 读取当前生效的 `vocab.json`（含内置别名与中文语境提示组）。
pub fn get_vocab() -> Result<Vocab, String> {
    let st = cell().read().unwrap();
    st.ensure_loaded()?;
    Ok(st.vocab.clone())
}

/// 新增或编辑 `vocab.json` 中的一条词条，原子写盘并立刻重建内存匹配器（免重启）。
pub fn save_vocab_entry(
    canonical: &str,
    aliases: Vec<String>,
    prev_canonical: Option<&str>,
) -> Result<Vocab, String> {
    let can = clean_term(canonical, "标准写法")?;
    let clean = clean_aliases(&can, aliases)?;
    let ck = norm_key(&can);
    let pk = prev_canonical.map(norm_key).filter(|k| !k.is_empty());
    let mut st = cell().write().unwrap();
    st.ensure_loaded()?;
    let mut next = st.vocab.clone();
    let target_idx = pk
        .as_deref()
        .and_then(|k| next.entries.iter().position(|e| norm_key(&e.canonical) == k))
        .or_else(|| next.entries.iter().position(|e| norm_key(&e.canonical) == ck));
    if let Some(idx) = target_idx {
        if let Some(dup_idx) = next.entries.iter().position(|e| norm_key(&e.canonical) == ck) {
            if dup_idx != idx {
                let mut merged = clean;
                for a in next.entries[dup_idx].aliases.clone() {
                    let ak = norm_key(&a);
                    if ak != ck && !merged.iter().any(|x| norm_key(x) == ak) {
                        merged.push(a);
                    }
                }
                next.entries[dup_idx].aliases = merged;
                next.entries.remove(idx);
            } else {
                next.entries[idx] = AliasEntry { canonical: can, aliases: clean };
            }
        } else {
            next.entries[idx] = AliasEntry { canonical: can, aliases: clean };
        }
    } else {
        next.entries.insert(0, AliasEntry { canonical: can, aliases: clean });
    }
    replace_json("vocab.json", &next)?;
    st.vocab = next.clone();
    st.rebuild();
    Ok(next)
}

/// 删除 `vocab.json` 中的一条词条，立刻生效（免重启）。
pub fn remove_vocab_entry(canonical: &str) -> Result<Vocab, String> {
    let ck = norm_key(canonical);
    let mut st = cell().write().unwrap();
    st.ensure_loaded()?;
    let mut next = st.vocab.clone();
    next.entries.retain(|e| norm_key(&e.canonical) != ck);
    replace_json("vocab.json", &next)?;
    st.vocab = next.clone();
    st.rebuild();
    Ok(next)
}

/// 整份保存 `vocab.json` 的中文语境提示组，原子写盘并立刻生效（免重启）。
pub fn save_context_groups(groups: Vec<ContextGroup>) -> Result<Vocab, String> {
    let mut cleaned = Vec::with_capacity(groups.len());
    let clean_list = |items: Vec<String>| -> Vec<String> {
        let mut out = Vec::new();
        for raw in items {
            let t = raw.trim();
            if t.is_empty() || t.contains(['\n', '\r']) || t.chars().count() > 80 {
                continue;
            }
            if !out.iter().any(|x: &String| x.eq_ignore_ascii_case(t)) {
                out.push(t.to_string());
            }
        }
        out
    };
    for g in groups {
        let triggers = clean_list(g.triggers);
        let terms = clean_list(g.terms);
        if !triggers.is_empty() && !terms.is_empty() {
            cleaned.push(ContextGroup { triggers, terms });
        }
    }
    let mut st = cell().write().unwrap();
    st.ensure_loaded()?;
    let mut next = st.vocab.clone();
    next.context = cleaned;
    replace_json("vocab.json", &next)?;
    st.vocab = next.clone();
    st.rebuild();
    Ok(next)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seed_updates_reach_existing_dictionaries() {
        let mut state = State::default();
        state.base.push(AliasEntry { canonical: "VioRelay".into(), aliases: vec!["BioRelay".into()] });
        state.rebuild();
        assert_eq!(state.dict.apply("那个file relay的听写模式").0, "那个VioRelay的听写模式");
        assert_eq!(state.dict.apply("Fire Relay 听写").0, "VioRelay 听写");
        assert_eq!(state.base[0].aliases, ["BioRelay"]);
        assert_eq!(state.dict.apply("type this, Tablet, 精神和正义").0, "type this, Tablet, 精神和正义");
        assert!(state.dict.candidates_for("我用 type this", 12).contains(&"Typeless".to_owned()));
        // 真实翻车回归：tablet 必须召回 Typeless，绝不能误召回 Fable 5 或 Fable
        state.base.push(AliasEntry { canonical: "Fable 5".into(), aliases: vec![] });
        state.base.push(AliasEntry { canonical: "Fable".into(), aliases: vec![] });
        state.rebuild();
        let cand = state.dict.candidates_for("它转录的真的是跟tablet差不多了吗", 12);
        assert!(cand.contains(&"Typeless".to_owned()), "cand={cand:?}");
        assert!(!cand.contains(&"Fable 5".to_owned()), "cand={cand:?}");
        assert!(!cand.contains(&"Fable".to_owned()), "cand={cand:?}");
        assert_eq!(state.dict.apply("type list 和 tablist 都改对").0, "Typeless 和 Typeless 都改对");
        // 2026-12-16 用户批注：山谷ready / 山谷分类 是山谷Valley；Alight 常被听成 Aligned，但 Aligned 是正常英文词，只召回进 <terms>，不硬替换
        assert_eq!(state.dict.apply("命名为山谷ready plan.md，看山谷分类的提交").0, "命名为山谷Valley plan.md，看山谷Valley的提交");
        assert_eq!(state.dict.apply("文件夹就叫Aligned吧").0, "文件夹就叫Aligned吧");
        let cand = state.dict.candidates_for("文件夹就叫Aligned吧", 12);
        assert!(cand.contains(&"Alight".to_owned()), "cand={cand:?}");
    }

    #[test]
    fn first_correction_is_learned_and_survives_serialization() {
        let mut store = LearnedStore::default();
        assert_eq!(note_correction(&mut store, "tabless", "Typeless", "test", true).1.as_deref(), Some("Typeless"));
        let restored: LearnedStore = serde_json::from_slice(&serde_json::to_vec(&store).unwrap()).unwrap();
        // 同一条再改一次不重复入库。
        let mut again = restored.clone();
        assert_eq!(note_correction(&mut again, "TABLess", "Typeless", "test", true), (false, None));
        let mut state = State { learned: restored, ..Default::default() };
        state.rebuild();
        assert_eq!(state.dict.apply("试一下 tabless").0, "试一下 Typeless");
        // 不自动的（单字、虚词）改多少次都只进建议。
        let mut store = LearnedStore::default();
        for _ in 0..3 { note_correction(&mut store, "扁肉", "扁食", "test", false); }
        assert!(store.learned.is_empty());
        assert_eq!(store.suggestions[0].count, 3);
    }

    #[test]
    fn decisions_stamp_only_what_changed() {
        let old: Decisions = serde_json::from_str(r#"{"accept":{"a":false,"b":true},"canonical":{},"sound_alike":true}"#).unwrap();
        let mut filled = old.clone();
        filled.restamp(&old, true);
        assert_eq!(filled.stamps.len(), 2);
        assert_eq!(serde_json::to_value(&filled).unwrap()["sound_alike"], true);
        // 前端传来的不带 stamps 和旧字段；只有改了的 b、新加的 c 换时间
        let mut next: Decisions = serde_json::from_str(r#"{"accept":{"a":false,"b":false,"c":true},"canonical":{}}"#).unwrap();
        let before = filled.stamps["a"].updated;
        std::thread::sleep(std::time::Duration::from_millis(5));
        next.restamp(&filled, false);
        assert_eq!(next.stamps["a"].updated, before);
        assert!(next.stamps["b"].updated > before && next.stamps["c"].updated > before);
        assert_eq!(next.extra, filled.extra);
        // 没改决定：和旧的相等，set_dictionary 不写盘
        let mut same: Decisions = serde_json::from_str(r#"{"accept":{"a":false,"b":false,"c":true},"canonical":{}}"#).unwrap();
        same.restamp(&next, false);
        assert!(same == next);
    }

    #[test]
    fn removed_word_leaves_blank_marker_and_revives() {
        let mut store = LearnedStore::default();
        note_correction(&mut store, "柯德克斯", "Kodexx", "test", true);
        let id = store.learned[0].id.clone();
        assert_eq!(id.len(), 32);
        assert!(store.learned[0].updated > 0);
        bury(&mut store.learned[0]);
        assert!(store.learned[0].deleted && store.learned[0].aliases.is_empty());
        let mut state = State { learned: store.clone(), ..Default::default() };
        state.rebuild();
        assert_eq!(state.dict.apply("用柯德克斯").0, "用柯德克斯");
        assert!(!state.dict.is_canonical("Kodexx"));
        // 删掉的标记不挡住再学：同一个词复活，编号不变
        assert_eq!(note_correction(&mut store, "柯德克斯", "Kodexx", "test", true).1.as_deref(), Some("Kodexx"));
        assert_eq!(store.learned.len(), 1);
        assert_eq!(store.learned[0].id, id);
        assert!(!store.learned[0].deleted);
        state.learned = store;
        state.rebuild();
        assert_eq!(state.dict.apply("用柯德克斯").0, "用Kodexx");
        // 旧格式（没有同步字段）照样读得进来
        let old: LearnedStore = serde_json::from_str(r#"{"learned":[{"canonical":"改写","aliases":["感谢"],"added":"2026-12-16 14:04"}]}"#).unwrap();
        assert!(old.learned[0].id.is_empty() && !old.learned[0].deleted);
    }
}
