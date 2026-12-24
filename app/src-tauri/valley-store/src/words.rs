//! 统一词典 `words.json`：三源合一（词条 + 语境提示组 + 待确认建议），桌面与手机共用。
//! - 词条 `id` 由 `norm_key(&canonical)` 确定性算出；改名 = 删旧加新。
//! - 首次加载时若 `words.json` 不存在，从旧三文件 `dictionary-v2.json` / `learned.json` / `vocab.json` 自动转换（旧文件留作备份不删）。
//! - 每次写入原子落盘（临时文件 + sync_all + rename），并返回需要同步到云端的 `(tbl, id, updated)` 列表。

use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::path::Path;

use serde::Deserialize;
use valley_text::dict::{
    AliasEntry, Dict, LearnedStore, SyncContextGroup, SyncSuggestion, Vocab, WordEntry, WordState,
    WordsFile,
};
use valley_text::phonetic::norm_key;

use crate::{bump_ts, now_iso_cn, now_ms};

pub const WORDS_FILE: &str = "words.json";

/// 本次修改涉及的同步行（供调用方登记到 SQLite `sync_outbox`）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DirtyRow {
    pub tbl: &'static str,
    pub id: String,
    pub updated: i64,
}

fn fnv1a64(s: &str) -> String {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in s.as_bytes() {
        h ^= *b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    format!("ctx-{h:016x}")
}

pub fn context_id(triggers: &[String], terms: &[String]) -> String {
    let mut t1: Vec<String> = triggers.iter().map(|s| norm_key(s)).filter(|s| !s.is_empty()).collect();
    let mut t2: Vec<String> = terms.iter().map(|s| norm_key(s)).filter(|s| !s.is_empty()).collect();
    t1.sort();
    t1.dedup();
    t2.sort();
    t2.dedup();
    fnv1a64(&format!("{}|{}", t1.join(","), t2.join(",")))
}

pub fn suggestion_id(wrong: &str, right: &str) -> String {
    format!("{}->{}", norm_key(wrong), norm_key(right))
}

fn clean_term(raw: &str, label: &str) -> Result<String, String> {
    let t = raw.trim();
    if t.is_empty() || t.chars().count() > 80 || t.contains(['\n', '\r']) {
        return Err(format!("请填写 1–80 字的{label}，限一行"));
    }
    Ok(t.to_string())
}

fn same_form(a: &str, b: &str) -> bool {
    a.trim().to_lowercase() == b.trim().to_lowercase()
}

fn clean_aliases(canonical: &str, aliases: Vec<String>) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    for raw in aliases {
        let t = raw.trim();
        if t.is_empty() {
            continue;
        }
        let a = clean_term(t, "别名")?;
        if !same_form(&a, canonical) && !out.iter().any(|x: &String| same_form(x, &a)) {
            out.push(a);
        }
    }
    Ok(out)
}

fn clean_list(items: Vec<String>) -> Vec<String> {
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
}

pub fn write_atomic(dir: &Path, file: &WordsFile) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("无法创建目录：{e}"))?;
    let dest = dir.join(WORDS_FILE);
    let temp = dir.join("words.json.tmp");
    let bytes = serde_json::to_vec_pretty(file).map_err(|e| e.to_string())?;
    let write = || -> std::io::Result<()> {
        let mut f = std::fs::File::create(&temp)?;
        f.write_all(&bytes)?;
        f.sync_all()?;
        drop(f);
        std::fs::rename(&temp, &dest)
    };
    write().map_err(|e| format!("无法保存 {WORDS_FILE}：{e}"))
}

// ------------------------------------------------------------------ 旧三文件迁移至 words.json

#[derive(Deserialize, Default)]
#[serde(default)]
struct LegacyStamp {
    updated: i64,
    device: String,
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub(crate) struct LegacyDecisions {
    accept: HashMap<String, bool>,
    canonical: HashMap<String, String>,
    stamps: HashMap<String, LegacyStamp>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct LegacyDictionaryFile {
    entries: Vec<AliasEntry>,
    decisions: LegacyDecisions,
}

#[derive(Deserialize)]
struct TypelessSource {
    entries: Vec<TypelessEntry>,
}

#[derive(Deserialize)]
struct TypelessEntry {
    term: String,
}

fn typeless_by_key() -> HashMap<String, Vec<String>> {
    let src: TypelessSource =
        serde_json::from_str(include_str!("../../../src/data/typeless-dictionary.json"))
            .expect("typeless-dictionary.json 格式错误");
    let mut map: HashMap<String, Vec<String>> = HashMap::new();
    for e in src.entries {
        let k = norm_key(&e.term);
        let list = map.entry(k).or_default();
        if !list.contains(&e.term) {
            list.push(e.term);
        }
    }
    map
}

/// 从旧三文件转换生成 `WordsFile`（纯函数，不碰磁盘，方便单测与等价性校验）。
pub(crate) fn convert_legacy(
    base: &[AliasEntry],
    decisions: Option<&LegacyDecisions>,
    learned: &LearnedStore,
    vocab: &Vocab,
    device: &str,
) -> WordsFile {
    let mut words: Vec<WordEntry> = Vec::new();
    let mut idx_by_id: HashMap<String, usize> = HashMap::new();
    let mut claimed_aliases: HashSet<String> = HashSet::new();

    let mut upsert_active = |canonical: &str, aliases: &[String], updated: i64, dev: &str, from_vocab: bool| {
        let can = canonical.trim();
        let id = norm_key(can);
        if id.is_empty() {
            return;
        }
        let mut forms: Vec<String> = aliases
            .iter()
            .map(|a| a.trim().to_string())
            .filter(|a| !a.is_empty())
            .filter(|a| !from_vocab || !claimed_aliases.contains(a))
            .collect();
        for a in &forms {
            claimed_aliases.insert(a.clone());
        }
        if let Some(&idx) = idx_by_id.get(&id) {
            let entry = &mut words[idx];
            if from_vocab
                && can != entry.canonical
                && (!forms.is_empty() || (can.contains(' ') && !entry.canonical.contains(' ')))
            {
                let old_can = std::mem::replace(&mut entry.canonical, can.to_string());
                if !same_form(&old_can, &entry.canonical)
                    && !entry.aliases.iter().any(|x| same_form(x, &old_can))
                {
                    entry.aliases.push(old_can);
                }
            } else if !same_form(can, &entry.canonical) && !forms.iter().any(|x| same_form(x, can)) {
                forms.push(can.to_string());
            }
            for a in forms {
                if !same_form(&a, &entry.canonical) && !entry.aliases.iter().any(|x| same_form(x, &a)) {
                    entry.aliases.push(a);
                }
            }
            if updated > entry.updated {
                entry.updated = updated;
                if !dev.is_empty() {
                    entry.device = dev.to_string();
                }
            }
        } else {
            let mut dedup = Vec::new();
            for a in forms {
                if !same_form(&a, can) && !dedup.iter().any(|x: &String| same_form(x, &a)) {
                    dedup.push(a);
                }
            }
            idx_by_id.insert(id.clone(), words.len());
            words.push(WordEntry {
                id,
                canonical: can.to_string(),
                aliases: dedup,
                state: WordState::Active,
                updated: updated.max(1),
                deleted: false,
                device: dev.to_string(),
            });
        }
    };

    // 1. 已学到的生效词（最高优先级，与旧 Dict::build 顺序一致）
    for l in learned.learned.iter().filter(|l| !l.deleted) {
        let dev = if l.device.is_empty() { device } else { l.device.as_str() };
        upsert_active(&l.canonical, &l.aliases, l.updated.max(1), dev, false);
    }

    // 2. dictionary-v2.json 中的生效词条
    for e in base {
        let id = norm_key(&e.canonical);
        let stamp = decisions.and_then(|d| d.stamps.get(&id));
        let ts = stamp.map(|s| s.updated).unwrap_or(1).max(1);
        let dev = stamp
            .map(|s| s.device.as_str())
            .filter(|s| !s.is_empty())
            .unwrap_or(device);
        upsert_active(&e.canonical, &e.aliases, ts, dev, false);
    }

    // 3. vocab.json 中的词条（只补尚未被高优先级词条占用的别名；若 vocab 带手写别名或空格正写，则以 vocab 的标准写法为准并保留原写法为别名）
    for e in &vocab.entries {
        upsert_active(&e.canonical, &e.aliases, 1, device, true);
    }
    drop(upsert_active);

    // 4. dictionary-v2.json 里已忽略（accept=false）的词条
    if let Some(dec) = decisions {
        let td = typeless_by_key();
        let mut ignored_keys: Vec<&String> = dec
            .accept
            .iter()
            .filter(|(_, &v)| !v)
            .map(|(k, _)| k)
            .collect();
        ignored_keys.sort();
        for key in ignored_keys {
            if idx_by_id.contains_key(key) {
                continue;
            }
            let variants = td.get(key).cloned().unwrap_or_default();
            let canonical = dec
                .canonical
                .get(key)
                .cloned()
                .or_else(|| variants.first().cloned())
                .unwrap_or_else(|| key.clone());
            let aliases: Vec<String> = variants
                .into_iter()
                .filter(|v| norm_key(v) != *key && v != &canonical)
                .collect();
            let stamp = dec.stamps.get(key);
            let ts = stamp.map(|s| s.updated).unwrap_or(1).max(1);
            let dev = stamp
                .map(|s| s.device.as_str())
                .filter(|s| !s.is_empty())
                .unwrap_or(device);
            idx_by_id.insert(key.clone(), words.len());
            words.push(WordEntry {
                id: key.clone(),
                canonical,
                aliases,
                state: WordState::Ignored,
                updated: ts,
                deleted: false,
                device: dev.to_string(),
            });
        }
    }

    // 5. learned.json 里已软删除的词条（仅当该词不是生效词时保留墓碑）
    for l in learned.learned.iter().filter(|l| l.deleted) {
        let id = norm_key(&l.canonical);
        if id.is_empty() || idx_by_id.contains_key(&id) {
            continue;
        }
        let dev = if l.device.is_empty() { device } else { l.device.as_str() };
        idx_by_id.insert(id.clone(), words.len());
        words.push(WordEntry {
            id,
            canonical: l.canonical.trim().to_string(),
            aliases: Vec::new(),
            state: WordState::Active,
            updated: l.updated.max(1),
            deleted: true,
            device: dev.to_string(),
        });
    }

    // 6. 语境提示组（确定性 ID，保证电脑和手机迁移同一份 vocab.json 后 ID 一致）
    let mut contexts = Vec::with_capacity(vocab.context.len());
    let mut seen_ctx = HashSet::new();
    for g in &vocab.context {
        let id = context_id(&g.triggers, &g.terms);
        if seen_ctx.insert(id.clone()) {
            contexts.push(SyncContextGroup {
                id,
                triggers: g.triggers.clone(),
                terms: g.terms.clone(),
                updated: 1,
                deleted: false,
                device: device.to_string(),
            });
        }
    }

    // 7. 待确认建议（确定性 ID：`wrong_key->right_key`）
    let mut suggestions = Vec::with_capacity(learned.suggestions.len());
    let mut seen_sug = HashSet::new();
    for s in &learned.suggestions {
        let id = suggestion_id(&s.wrong, &s.right);
        if seen_sug.insert(id.clone()) {
            suggestions.push(SyncSuggestion {
                id,
                wrong: s.wrong.clone(),
                right: s.right.clone(),
                count: s.count.max(1),
                last: s.last.clone(),
                app: s.app.clone(),
                updated: 1,
                deleted: false,
                device: device.to_string(),
            });
        }
    }

    WordsFile {
        version: 1,
        words,
        contexts,
        suggestions,
    }
}

/// 若 `dir/words.json` 不存在，则从旧三文件转换生成（或新装按内置词表初始化），旧文件原样留作备份。
pub fn migrate_if_needed(dir: &Path, device: &str) -> Result<bool, String> {
    if dir.join(WORDS_FILE).exists() {
        return Ok(false);
    }
    let read_opt = |name: &str| -> Result<Option<Vec<u8>>, String> {
        match std::fs::read(dir.join(name)) {
            Ok(d) => Ok(Some(d)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(format!("{name} 读取失败：{e}")),
        }
    };
    let d2_raw = read_opt("dictionary-v2.json")?;
    let ln_raw = read_opt("learned.json")?;
    let vb_raw = read_opt("vocab.json")?;

    let d2: Option<LegacyDictionaryFile> = match d2_raw {
        Some(b) => Some(serde_json::from_slice(&b).map_err(|e| format!("dictionary-v2.json 格式异常：{e}"))?),
        None => None,
    };
    let learned: LearnedStore = match ln_raw {
        Some(b) => serde_json::from_slice(&b).map_err(|e| format!("learned.json 格式异常：{e}"))?,
        None => LearnedStore::default(),
    };
    let vocab: Vocab = match vb_raw {
        Some(b) => serde_json::from_slice(&b).map_err(|e| format!("vocab.json 格式异常：{e}"))?,
        None => Vocab::builtin(),
    };

    let base = d2.as_ref().map(|x| x.entries.as_slice()).unwrap_or(&[]);
    let decisions = d2.as_ref().map(|x| &x.decisions);
    let file = convert_legacy(base, decisions, &learned, &vocab, device);
    write_atomic(dir, &file)?;
    Ok(true)
}

/// 读取 `dir/words.json`；若不存在且 `allow_legacy_fallback` 为真则内存转换旧三文件（不写盘，用于只读回放）。
pub fn load_file(dir: &Path, device: &str, allow_legacy_fallback: bool) -> Result<WordsFile, String> {
    let path = dir.join(WORDS_FILE);
    match std::fs::read(&path) {
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(|e| format!("{WORDS_FILE} 格式异常：{e}")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound && allow_legacy_fallback => {
            let read_opt = |name: &str| -> Result<Option<Vec<u8>>, String> {
                match std::fs::read(dir.join(name)) {
                    Ok(d) => Ok(Some(d)),
                    Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
                    Err(err) => Err(format!("{name} 读取失败：{err}")),
                }
            };
            let d2: Option<LegacyDictionaryFile> = match read_opt("dictionary-v2.json")? {
                Some(b) => Some(serde_json::from_slice(&b).map_err(|e| format!("dictionary-v2.json 格式异常：{e}"))?),
                None => None,
            };
            let learned: LearnedStore = match read_opt("learned.json")? {
                Some(b) => serde_json::from_slice(&b).map_err(|e| format!("learned.json 格式异常：{e}"))?,
                None => LearnedStore::default(),
            };
            let vocab: Vocab = match read_opt("vocab.json")? {
                Some(b) => serde_json::from_slice(&b).map_err(|e| format!("vocab.json 格式异常：{e}"))?,
                None => Vocab::builtin(),
            };
            Ok(convert_legacy(
                d2.as_ref().map(|x| x.entries.as_slice()).unwrap_or(&[]),
                d2.as_ref().map(|x| &x.decisions),
                &learned,
                &vocab,
                device,
            ))
        }
        Err(e) => Err(format!("{WORDS_FILE} 读取失败：{e}")),
    }
}

// ------------------------------------------------------------------ 增删改操作（纯变换，返回 DirtyRow 供同步）

/// 新增或编辑一条词条；若 `prev_id` 与新 `id` 不同，等价于「删旧加新」。
pub fn save_word(
    file: &mut WordsFile,
    canonical: &str,
    aliases: Vec<String>,
    state: WordState,
    prev_id: Option<&str>,
    device: &str,
) -> Result<Vec<DirtyRow>, String> {
    let can = clean_term(canonical, "标准写法")?;
    let clean = clean_aliases(&can, aliases)?;
    let id = norm_key(&can);
    if id.is_empty() {
        return Err("标准写法不能为空".into());
    }
    let mut dirty = Vec::new();
    // 改名 = 删旧加新
    if let Some(old_key) = prev_id.map(norm_key).filter(|k| !k.is_empty() && *k != id) {
        if let Some(old) = file.words.iter_mut().find(|w| w.id == old_key && !w.deleted) {
            old.deleted = true;
            old.aliases.clear();
            old.updated = bump_ts(old.updated);
            old.device = device.to_string();
            dirty.push(DirtyRow { tbl: "word", id: old.id.clone(), updated: old.updated });
        }
    }
    if let Some(existing) = file.words.iter_mut().find(|w| w.id == id) {
        existing.canonical = can;
        existing.aliases = clean;
        existing.state = state;
        existing.deleted = false;
        existing.updated = bump_ts(existing.updated);
        existing.device = device.to_string();
        dirty.push(DirtyRow { tbl: "word", id: existing.id.clone(), updated: existing.updated });
    } else {
        let updated = now_ms().max(1);
        file.words.insert(
            0,
            WordEntry {
                id: id.clone(),
                canonical: can,
                aliases: clean,
                state,
                updated,
                deleted: false,
                device: device.to_string(),
            },
        );
        dirty.push(DirtyRow { tbl: "word", id, updated });
    }
    Ok(dirty)
}

/// 切换词条状态（启用 / 待确认 / 已忽略）。
pub fn set_word_state(
    file: &mut WordsFile,
    id_or_canonical: &str,
    state: WordState,
    device: &str,
) -> Result<Vec<DirtyRow>, String> {
    let key = norm_key(id_or_canonical);
    let Some(w) = file.words.iter_mut().find(|w| w.id == key) else {
        return Err("找不到这条词".into());
    };
    w.state = state;
    w.deleted = false;
    w.updated = bump_ts(w.updated);
    w.device = device.to_string();
    Ok(vec![DirtyRow { tbl: "word", id: w.id.clone(), updated: w.updated }])
}

/// 真正删除一条词条（留空白墓碑并从生效词库移除，彻底修复旧版导入词删不掉的问题）。
pub fn delete_word(
    file: &mut WordsFile,
    id_or_canonical: &str,
    device: &str,
) -> Result<Vec<DirtyRow>, String> {
    let key = norm_key(id_or_canonical);
    let mut dirty = Vec::new();
    for w in file.words.iter_mut().filter(|w| w.id == key && !w.deleted) {
        w.deleted = true;
        w.aliases.clear();
        w.updated = bump_ts(w.updated);
        w.device = device.to_string();
        dirty.push(DirtyRow { tbl: "word", id: w.id.clone(), updated: w.updated });
    }
    Ok(dirty)
}

/// 记录手动改词：明确词条直接入词库并生效，不确定的进待确认建议。
pub fn record_correction(
    file: &mut WordsFile,
    dict: &Dict,
    wrong: &str,
    right: &str,
    app: &str,
    auto: bool,
    device: &str,
) -> (bool, Option<String>, Vec<DirtyRow>) {
    let wrong = wrong.trim();
    let right = right.trim();
    let wk = norm_key(wrong);
    let rk = norm_key(right);
    if wk.is_empty() || rk.is_empty() || wrong == right {
        return (false, None, Vec::new());
    }
    if file.words.iter().any(|w| {
        !w.deleted
            && w.state == WordState::Active
            && w.canonical == right
            && (w.id == wk || w.aliases.iter().any(|a| norm_key(a) == wk))
    }) {
        return (false, None, Vec::new());
    }

    let eligible = auto && !dict.is_canonical(wrong);
    let ts_iso = now_iso_cn();
    let sid = suggestion_id(wrong, right);
    let mut dirty = Vec::new();

    if eligible {
        if let Some(s) = file.suggestions.iter_mut().find(|s| s.id == sid && !s.deleted) {
            s.deleted = true;
            s.updated = bump_ts(s.updated);
            s.device = device.to_string();
            dirty.push(DirtyRow { tbl: "suggestion", id: s.id.clone(), updated: s.updated });
        }
        if let Some(w_dirty) = promote_word(file, right, wrong, device) {
            dirty.push(w_dirty);
        }
        return (true, Some(right.to_owned()), dirty);
    }

    if let Some(s) = file.suggestions.iter_mut().find(|s| s.id == sid) {
        let was_deleted = s.deleted;
        s.deleted = false;
        s.wrong = wrong.to_owned();
        s.right = right.to_owned();
        s.count = if was_deleted { 1 } else { s.count.saturating_add(1) };
        s.last = ts_iso;
        s.app = app.to_owned();
        s.updated = bump_ts(s.updated);
        s.device = device.to_string();
        dirty.push(DirtyRow { tbl: "suggestion", id: s.id.clone(), updated: s.updated });
    } else {
        let updated = now_ms().max(1);
        file.suggestions.insert(
            0,
            SyncSuggestion {
                id: sid.clone(),
                wrong: wrong.to_owned(),
                right: right.to_owned(),
                count: 1,
                last: ts_iso,
                app: app.to_owned(),
                updated,
                deleted: false,
                device: device.to_string(),
            },
        );
        dirty.push(DirtyRow { tbl: "suggestion", id: sid, updated });
    }
    (true, None, dirty)
}

fn promote_word(file: &mut WordsFile, canonical: &str, alias: &str, device: &str) -> Option<DirtyRow> {
    let ck = norm_key(canonical);
    if ck.is_empty() {
        return None;
    }
    if let Some(existing) = file.words.iter_mut().find(|w| w.id == ck) {
        let revive = existing.deleted || existing.state != WordState::Active;
        if existing.deleted {
            existing.aliases.clear();
        }
        existing.deleted = false;
        existing.state = WordState::Active;
        existing.canonical = canonical.to_string();
        let add = !alias.trim().is_empty()
            && !same_form(alias, &existing.canonical)
            && !existing.aliases.iter().any(|a| same_form(a, alias));
        if add {
            existing.aliases.push(alias.to_string());
        }
        if revive || add {
            existing.updated = bump_ts(existing.updated);
            existing.device = device.to_string();
            return Some(DirtyRow {
                tbl: "word",
                id: existing.id.clone(),
                updated: existing.updated,
            });
        }
        return None;
    }
    let aliases = if alias.trim().is_empty() || same_form(alias, canonical) {
        Vec::new()
    } else {
        vec![alias.trim().to_string()]
    };
    let updated = now_ms().max(1);
    file.words.insert(
        0,
        WordEntry {
            id: ck.clone(),
            canonical: canonical.to_string(),
            aliases,
            state: WordState::Active,
            updated,
            deleted: false,
            device: device.to_string(),
        },
    );
    Some(DirtyRow { tbl: "word", id: ck, updated })
}

pub fn accept_suggestion(
    file: &mut WordsFile,
    wrong: &str,
    right: &str,
    device: &str,
) -> Result<Vec<DirtyRow>, String> {
    let wrong = wrong.trim();
    let right = clean_term(right, "标准写法")?;
    if wrong.chars().count() > 80 || wrong.contains(['\n', '\r']) {
        return Err("请填写 1–80 字的标准写法，限一行".into());
    }
    let wk = norm_key(wrong);
    let rk = norm_key(&right);
    let mut dirty = Vec::new();
    let sid = suggestion_id(wrong, &right);
    for s in file.suggestions.iter_mut().filter(|s| s.id == sid && !s.deleted) {
        s.deleted = true;
        s.updated = bump_ts(s.updated);
        s.device = device.to_string();
        dirty.push(DirtyRow { tbl: "suggestion", id: s.id.clone(), updated: s.updated });
    }
    if !wk.is_empty() && wk != rk {
        for w in file.words.iter_mut().filter(|w| !w.deleted && w.id != rk) {
            let before = w.aliases.len();
            w.aliases.retain(|a| norm_key(a) != wk);
            if w.aliases.len() != before {
                w.updated = bump_ts(w.updated);
                w.device = device.to_string();
                dirty.push(DirtyRow { tbl: "word", id: w.id.clone(), updated: w.updated });
            }
        }
    }
    if let Some(d) = promote_word(file, &right, wrong, device) {
        dirty.push(d);
    }
    Ok(dirty)
}

pub fn dismiss_suggestion(
    file: &mut WordsFile,
    wrong: &str,
    right: &str,
    device: &str,
) -> Vec<DirtyRow> {
    let sid = suggestion_id(wrong, right);
    let mut dirty = Vec::new();
    for s in file.suggestions.iter_mut().filter(|s| s.id == sid && !s.deleted) {
        s.deleted = true;
        s.updated = bump_ts(s.updated);
        s.device = device.to_string();
        dirty.push(DirtyRow { tbl: "suggestion", id: s.id.clone(), updated: s.updated });
    }
    dirty
}

/// 撤销刚学会的一条：去掉别名；若原本是新建的词且已无别名，则整条软删除。
pub fn undo_correction(
    file: &mut WordsFile,
    wrong: &str,
    right: &str,
    device: &str,
) -> Vec<DirtyRow> {
    let wk = norm_key(wrong);
    let rk = norm_key(right);
    let mut dirty = Vec::new();
    for w in file.words.iter_mut().filter(|w| !w.deleted && w.id == rk) {
        let before = w.aliases.len();
        w.aliases.retain(|a| norm_key(a) != wk);
        if w.aliases.is_empty() && before > 0 {
            w.deleted = true;
            w.updated = bump_ts(w.updated);
            w.device = device.to_string();
            dirty.push(DirtyRow { tbl: "word", id: w.id.clone(), updated: w.updated });
        } else if w.aliases.len() != before {
            w.updated = bump_ts(w.updated);
            w.device = device.to_string();
            dirty.push(DirtyRow { tbl: "word", id: w.id.clone(), updated: w.updated });
        }
    }
    dirty
}

pub fn save_context_group(
    file: &mut WordsFile,
    id: Option<&str>,
    triggers: Vec<String>,
    terms: Vec<String>,
    device: &str,
) -> Result<Vec<DirtyRow>, String> {
    let triggers = clean_list(triggers);
    let terms = clean_list(terms);
    if triggers.is_empty() || terms.is_empty() {
        return Err("触发词和提示词都不能为空".into());
    }
    if let Some(gid) = id.filter(|s| !s.trim().is_empty()) {
        if let Some(existing) = file.contexts.iter_mut().find(|c| c.id == gid) {
            existing.triggers = triggers;
            existing.terms = terms;
            existing.deleted = false;
            existing.updated = bump_ts(existing.updated);
            existing.device = device.to_string();
            return Ok(vec![DirtyRow {
                tbl: "context",
                id: existing.id.clone(),
                updated: existing.updated,
            }]);
        }
    }
    let gid = context_id(&triggers, &terms);
    if let Some(existing) = file.contexts.iter_mut().find(|c| c.id == gid) {
        existing.triggers = triggers;
        existing.terms = terms;
        existing.deleted = false;
        existing.updated = bump_ts(existing.updated);
        existing.device = device.to_string();
        return Ok(vec![DirtyRow { tbl: "context", id: gid, updated: existing.updated }]);
    }
    let updated = now_ms().max(1);
    file.contexts.insert(
        0,
        SyncContextGroup {
            id: gid.clone(),
            triggers,
            terms,
            updated,
            deleted: false,
            device: device.to_string(),
        },
    );
    Ok(vec![DirtyRow { tbl: "context", id: gid, updated }])
}

pub fn delete_context_group(
    file: &mut WordsFile,
    id: &str,
    device: &str,
) -> Vec<DirtyRow> {
    let mut dirty = Vec::new();
    for c in file.contexts.iter_mut().filter(|c| c.id == id && !c.deleted) {
        c.deleted = true;
        c.triggers.clear();
        c.terms.clear();
        c.updated = bump_ts(c.updated);
        c.device = device.to_string();
        dirty.push(DirtyRow { tbl: "context", id: c.id.clone(), updated: c.updated });
    }
    dirty
}

// ------------------------------------------------------------------ 远端 LWW 合并（阶段三同步复用）

fn wins(remote_updated: i64, remote_device: &str, local_updated: i64, local_device: &str) -> bool {
    (remote_updated, remote_device) > (local_updated, local_device)
}

pub fn merge_remote_word(file: &mut WordsFile, remote: WordEntry) -> bool {
    if let Some(local) = file.words.iter_mut().find(|w| w.id == remote.id) {
        if wins(remote.updated, &remote.device, local.updated, &local.device) {
            *local = remote;
            return true;
        }
        return false;
    }
    file.words.insert(0, remote);
    true
}

pub fn merge_remote_context(file: &mut WordsFile, remote: SyncContextGroup) -> bool {
    if let Some(local) = file.contexts.iter_mut().find(|c| c.id == remote.id) {
        if wins(remote.updated, &remote.device, local.updated, &local.device) {
            *local = remote;
            return true;
        }
        return false;
    }
    file.contexts.insert(0, remote);
    true
}

pub fn merge_remote_suggestion(file: &mut WordsFile, remote: SyncSuggestion) -> bool {
    if let Some(local) = file.suggestions.iter_mut().find(|s| s.id == remote.id) {
        if wins(remote.updated, &remote.device, local.updated, &local.device) {
            *local = remote;
            return true;
        }
        return false;
    }
    file.suggestions.insert(0, remote);
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rename_deletes_old_and_creates_new_with_norm_key_id() {
        let mut f = WordsFile { version: 1, ..Default::default() };
        let d1 = save_word(&mut f, "Typeless", vec!["tabless".into()], WordState::Active, None, "pc").unwrap();
        assert_eq!(d1.len(), 1);
        assert_eq!(d1[0].id, "typeless");

        let d2 = save_word(&mut f, "ValleyVoice", vec!["山谷".into()], WordState::Active, Some("typeless"), "pc").unwrap();
        assert_eq!(d2.len(), 2);
        let old = f.words.iter().find(|w| w.id == "typeless").unwrap();
        assert!(old.deleted && old.aliases.is_empty());
        let new = f.words.iter().find(|w| w.id == "valleyvoice").unwrap();
        assert!(!new.deleted && new.canonical == "ValleyVoice");
    }

    #[test]
    fn deleting_imported_word_actually_removes_it_from_matcher() {
        let base = vec![AliasEntry { canonical: "VioRelay".into(), aliases: vec!["BioRelay".into()] }];
        let mut f = convert_legacy(&base, None, &LearnedStore::default(), &Vocab::default(), "pc");
        assert_eq!(Dict::from_words(&f).apply("用 BioRelay").0, "用 VioRelay");
        delete_word(&mut f, "viorelay", "pc").unwrap();
        assert_eq!(Dict::from_words(&f).apply("用 BioRelay").0, "用 BioRelay");
        assert!(f.words.iter().find(|w| w.id == "viorelay").unwrap().deleted);
    }

    #[test]
    fn same_word_learned_on_two_devices_shares_id_and_merges_lww() {
        let mut pc = WordsFile { version: 1, ..Default::default() };
        let mut phone = WordsFile { version: 1, ..Default::default() };
        save_word(&mut pc, "ZeppBridge", vec!["ZapBridge".into()], WordState::Active, None, "pc").unwrap();
        save_word(&mut phone, "ZeppBridge", vec!["Zebra Bridge".into()], WordState::Active, None, "phone").unwrap();
        let w_pc = pc.words[0].clone();
        let mut w_phone = phone.words[0].clone();
        w_phone.updated = w_pc.updated + 10;
        assert_eq!(w_pc.id, w_phone.id);
        assert!(merge_remote_word(&mut pc, w_phone));
        assert_eq!(pc.words.len(), 1);
        assert_eq!(pc.words[0].aliases, vec!["Zebra Bridge"]);
    }

    #[test]
    #[ignore = "对本机历史库全部山谷原文做新旧词典逐条等价验收"]
    fn verify_live_backup_equivalence() {
        let dir = std::env::var_os("VALLEY_EQUIV_DIR").expect("VALLEY_EQUIV_DIR");
        let dir = std::path::PathBuf::from(dir);
        let old_dict = Dict::load_legacy(&dir).unwrap();
        let file = load_file(&dir, "test-dev", true).unwrap();
        let new_dict = Dict::from_words(&file);

        let db = rusqlite::Connection::open(dir.join("history.sqlite3")).unwrap();
        let mut stmt = db.prepare("SELECT id, raw FROM entries WHERE source='valley' AND raw<>'' ORDER BY started").unwrap();
        let rows: Vec<(String, String)> = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).unwrap()
            .collect::<rusqlite::Result<_>>().unwrap();
        let mut apply_diffs = 0usize;
        let mut cand_exact_diffs = 0usize;
        let mut cand_semantic_diffs = 0usize;
        for (id, raw) in &rows {
            let norm = valley_text::text::normalize(raw);
            let (old_a, _) = old_dict.apply(&norm);
            let (new_a, _) = new_dict.apply(&norm);
            if old_a != new_a {
                apply_diffs += 1;
                println!("APPLY DIFF {id}:\n  OLD: {old_a}\n  NEW: {new_a}");
            }
            let old_c = old_dict.candidates_for(&old_a, 15);
            let new_c = new_dict.candidates_for(&new_a, 15);
            if old_c != new_c {
                cand_exact_diffs += 1;
                let old_keys: std::collections::HashSet<String> = old_c.iter().map(|s| norm_key(s)).collect();
                let new_keys: std::collections::HashSet<String> = new_c.iter().map(|s| norm_key(s)).collect();
                if old_keys != new_keys {
                    cand_semantic_diffs += 1;
                    println!("CAND SEMANTIC DIFF {id}:\n  OLD: {old_c:?}\n  NEW: {new_c:?}");
                }
            }
        }
        println!(
            "EQUIV SUMMARY: checked={} apply_diffs={} cand_exact_diffs={} cand_semantic_diffs={}",
            rows.len(),
            apply_diffs,
            cand_exact_diffs,
            cand_semantic_diffs
        );
        assert_eq!(apply_diffs, 0, "apply_diffs > 0");
        assert_eq!(cand_semantic_diffs, 0, "cand_semantic_diffs > 0");
    }
}
