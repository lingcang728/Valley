//! 统一词典 `words.json`：三源合一（词条 + 语境提示组 + 学词记录），桌面与手机共用。
//! - 词条 `id` 由 `norm_key(&canonical)` 确定性算出；改名 = 删旧加新。
//! - 首次加载时若 `words.json` 不存在，从旧三文件 `dictionary-v2.json` / `learned.json` / `vocab.json` 自动转换（旧文件留作备份不删）。
//! - 每次写入原子落盘（临时文件 + sync_all + rename），并返回需要同步到云端的 `(tbl, id, updated)` 列表。

use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::path::Path;

use serde::{Deserialize, Serialize};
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
            let canonical = dec.canonical.get(key).cloned().unwrap_or_else(|| key.clone());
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
                aliases: Vec::new(),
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

    // 7. 学词记录（确定性 ID：`wrong_key->right_key`）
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
        snippets:vec![],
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
    let (unsafe_forms,clean): (Vec<_>,Vec<_>) = clean_aliases(&can, aliases)?.into_iter().partition(|alias|
        state == WordState::Active && valley_text::dict::check_dangerous_hard_alias(alias,&can));
    let id = norm_key(&can);
    if id.is_empty() {
        return Err("标准写法不能为空".into());
    }
    let mut dirty = Vec::new();
    if !unsafe_forms.is_empty() {
        dirty.extend(save_context_group(file,None,unsafe_forms,vec![can.clone()],device)?);
    }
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

/// 切换词条状态（启用 / 已忽略）。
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

/// 记录变更前词条的快照，用于精确撤销而不误伤原有词条或覆盖后续编辑。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PriorWord {
    pub canonical: String,
    pub aliases: Vec<String>,
    pub state: WordState,
    pub deleted: bool,
}

/// 一次学词 / 收词操作的可撤销凭据（带写后版本号，支持并发冲突检测）。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UndoWordOp {
    pub word_id: String,
    /// `None` 表示本次操作前词表中不存在该 id，撤销时软删除。
    pub prior: Option<PriorWord>,
    /// 本次新增的别名（用于展示与诊断）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub added_alias: Option<String>,
    /// 本次写入后的 `updated` 版本号；撤销前若已被后续本地或云端改动覆盖，则拒绝盲目回写。
    pub expected_updated: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dismissed_suggestion_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dismissed_suggestion_updated: Option<i64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub stripped_from: Vec<(String, String, i64)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UndoStatus {
    Reverted,
    Conflict,
    Noop,
}

#[derive(Clone, Debug)]
pub struct UndoOutcome {
    pub status: UndoStatus,
    pub dirty: Vec<DirtyRow>,
}

#[derive(Clone, Debug)]
pub struct RecordCorrectionOutcome {
    pub changed: bool,
    pub learned_word: Option<String>,
    pub dirty: Vec<DirtyRow>,
    pub receipt: Option<UndoWordOp>,
}

#[derive(Clone, Debug)]
pub struct AcceptSuggestionOutcome {
    pub dirty: Vec<DirtyRow>,
    pub receipt: Option<UndoWordOp>,
}

/// 记录手动改词：明确词条直接入词库并生效，拿不准的只默默记着，第二次才生效。
pub fn record_correction(
    file: &mut WordsFile,
    dict: &Dict,
    wrong: &str,
    right: &str,
    app: &str,
    auto: bool,
    device: &str,
) -> (bool, Option<String>, Vec<DirtyRow>) {
    let out = record_correction_receipt(file, dict, wrong, right, app, auto, device);
    (out.changed, out.learned_word, out.dirty)
}

/// 只改过一次、拿不准的更正最多记 30 天。
const QUIET_TTL_MS: i64 = 30 * 24 * 3600 * 1000;

/// 记录手动改词并返回可精确撤销的凭据（保护已有词、忽略态与后续编辑）。
pub fn record_correction_receipt(
    file: &mut WordsFile,
    dict: &Dict,
    wrong: &str,
    right: &str,
    app: &str,
    auto: bool,
    device: &str,
) -> RecordCorrectionOutcome {
    let wrong = wrong.trim();
    let right = right.trim();
    let wk = norm_key(wrong);
    let rk = norm_key(right);
    if wk.is_empty() || rk.is_empty() || wrong == right {
        return RecordCorrectionOutcome {
            changed: false,
            learned_word: None,
            dirty: Vec::new(),
            receipt: None,
        };
    }
    // 把词典换出来的词又改回去：这条别名学错了，忘掉它。
    if let Some(w) = file.words.iter_mut().find(|w| {
        !w.deleted && w.state == WordState::Active && w.id == wk && w.id != rk && w.aliases.iter().any(|a| norm_key(a) == rk)
    }) {
        let prior = PriorWord { canonical: w.canonical.clone(), aliases: w.aliases.clone(), state: w.state, deleted: w.deleted };
        w.aliases.retain(|a| norm_key(a) != rk);
        w.updated = bump_ts(w.updated);
        w.device = device.to_string();
        let receipt = UndoWordOp {
            word_id: w.id.clone(),
            prior: Some(prior),
            added_alias: None,
            expected_updated: w.updated,
            dismissed_suggestion_id: None,
            dismissed_suggestion_updated: None,
            stripped_from: Vec::new(),
        };
        return RecordCorrectionOutcome {
            changed: true,
            learned_word: Some(right.to_owned()),
            dirty: vec![DirtyRow { tbl: "word", id: receipt.word_id.clone(), updated: receipt.expected_updated }],
            receipt: Some(receipt),
        };
    }
    // 之前提醒过「右 → 左」，这次反着改，那条提醒也作废。
    let back = dismiss_suggestion(file, right, wrong, device);
    if !back.is_empty() || !valley_text::phonetic::sounds_like(wrong, right) {
        return RecordCorrectionOutcome { changed: !back.is_empty(), learned_word: None, dirty: back, receipt: None };
    }
    if file.words.iter().any(|w| {
        !w.deleted
            && w.state == WordState::Active
            && w.canonical == right
            && (w.id == wk || w.aliases.iter().any(|a| norm_key(a) == wk))
    }) {
        return RecordCorrectionOutcome {
            changed: false,
            learned_word: None,
            dirty: Vec::new(),
            receipt: None,
        };
    }

    let sid = suggestion_id(wrong, right);
    // 拿不准的先默默记着，30 天内同一处再改一次才当真；过期的从头数。
    let now = now_ms();
    let live = |s: &SyncSuggestion| !s.deleted && (s.count >= 2 || now - s.updated <= QUIET_TTL_MS);
    let again = wrong.chars().count() >= 2 && file.suggestions.iter().any(|s| s.id == sid && live(s));
    let eligible = (auto || again) && !dict.is_canonical(wrong) && !valley_text::dict::check_dangerous_hard_alias(wrong,right);
    let ts_iso = now_iso_cn();
    let mut dirty = Vec::new();

    if eligible {
        let mut dismissed_sid = None;
        let mut dismissed_ts = None;
        if let Some(s) = file.suggestions.iter_mut().find(|s| s.id == sid && !s.deleted) {
            s.deleted = true;
            s.updated = bump_ts(s.updated);
            s.device = device.to_string();
            dismissed_sid = Some(s.id.clone());
            dismissed_ts = Some(s.updated);
            dirty.push(DirtyRow { tbl: "suggestion", id: s.id.clone(), updated: s.updated });
        }
        let receipt = if let Some((w_dirty, mut rec)) = promote_word_receipt(file, right, wrong, device) {
            rec.dismissed_suggestion_id = dismissed_sid;
            rec.dismissed_suggestion_updated = dismissed_ts;
            dirty.push(w_dirty);
            Some(rec)
        } else {
            None
        };
        return RecordCorrectionOutcome {
            changed: !dirty.is_empty(),
            learned_word: if receipt.is_some() { Some(right.to_owned()) } else { None },
            dirty,
            receipt,
        };
    }

    if let Some(s) = file.suggestions.iter_mut().find(|s| s.id == sid) {
        let restart = !live(s);
        s.deleted = false;
        s.wrong = wrong.to_owned();
        s.right = right.to_owned();
        s.count = if restart { 1 } else { s.count.saturating_add(1) };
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
    RecordCorrectionOutcome {
        changed: true,
        learned_word: None,
        dirty,
        receipt: None,
    }
}

fn promote_word_receipt(
    file: &mut WordsFile,
    canonical: &str,
    alias: &str,
    device: &str,
) -> Option<(DirtyRow, UndoWordOp)> {
    let ck = norm_key(canonical);
    if ck.is_empty() {
        return None;
    }
    let trimmed_alias = alias.trim();
    if let Some(existing) = file.words.iter_mut().find(|w| w.id == ck) {
        let prior = PriorWord {
            canonical: existing.canonical.clone(),
            aliases: existing.aliases.clone(),
            state: existing.state,
            deleted: existing.deleted,
        };
        let revive = existing.deleted || existing.state != WordState::Active;
        let rename_case = existing.canonical != canonical;
        if existing.deleted {
            existing.aliases.clear();
        }
        existing.deleted = false;
        existing.state = WordState::Active;
        existing.canonical = canonical.to_string();
        let add = !trimmed_alias.is_empty()
            && !same_form(trimmed_alias, &existing.canonical)
            && !existing.aliases.iter().any(|a| same_form(a, trimmed_alias));
        if add {
            existing.aliases.push(trimmed_alias.to_string());
        }
        if revive || add || rename_case {
            existing.updated = bump_ts(existing.updated);
            existing.device = device.to_string();
            let row = DirtyRow {
                tbl: "word",
                id: existing.id.clone(),
                updated: existing.updated,
            };
            let receipt = UndoWordOp {
                word_id: existing.id.clone(),
                prior: Some(prior),
                added_alias: if add { Some(trimmed_alias.to_string()) } else { None },
                expected_updated: existing.updated,
                dismissed_suggestion_id: None,
                dismissed_suggestion_updated: None,
                stripped_from: Vec::new(),
            };
            return Some((row, receipt));
        }
        return None;
    }
    let added_alias = if trimmed_alias.is_empty() || same_form(trimmed_alias, canonical) {
        None
    } else {
        Some(trimmed_alias.to_string())
    };
    let aliases = added_alias.iter().cloned().collect();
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
    let row = DirtyRow { tbl: "word", id: ck.clone(), updated };
    let receipt = UndoWordOp {
        word_id: ck,
        prior: None,
        added_alias,
        expected_updated: updated,
        dismissed_suggestion_id: None,
        dismissed_suggestion_updated: None,
        stripped_from: Vec::new(),
    };
    Some((row, receipt))
}

pub fn accept_suggestion(
    file: &mut WordsFile,
    wrong: &str,
    right: &str,
    device: &str,
) -> Result<Vec<DirtyRow>, String> {
    Ok(accept_suggestion_receipt(file, wrong, right, device)?.dirty)
}

pub fn accept_suggestion_receipt(
    file: &mut WordsFile,
    wrong: &str,
    right: &str,
    device: &str,
) -> Result<AcceptSuggestionOutcome, String> {
    let wrong = wrong.trim();
    let right = clean_term(right, "标准写法")?;
    if wrong.chars().count() > 80 || wrong.contains(['\n', '\r']) {
        return Err("请填写 1–80 字的标准写法，限一行".into());
    }
    let wk = norm_key(wrong);
    let rk = norm_key(&right);
    let mut dirty = Vec::new();
    let sid = suggestion_id(wrong, &right);
    let mut dismissed_sid = None;
    let mut dismissed_ts = None;
    for s in file.suggestions.iter_mut().filter(|s| s.id == sid && !s.deleted) {
        s.deleted = true;
        s.updated = bump_ts(s.updated);
        s.device = device.to_string();
        dismissed_sid = Some(s.id.clone());
        dismissed_ts = Some(s.updated);
        dirty.push(DirtyRow { tbl: "suggestion", id: s.id.clone(), updated: s.updated });
    }
    let mut stripped_from = Vec::new();
    if !wk.is_empty() && wk != rk {
        for w in file.words.iter_mut().filter(|w| !w.deleted && w.id != rk) {
            let mut removed: Vec<String> = Vec::new();
            w.aliases.retain(|a| {
                if norm_key(a) == wk {
                    removed.push(a.clone());
                    false
                } else {
                    true
                }
            });
            if !removed.is_empty() {
                w.updated = bump_ts(w.updated);
                w.device = device.to_string();
                for alias in removed {
                    stripped_from.push((w.id.clone(), alias, w.updated));
                }
                dirty.push(DirtyRow { tbl: "word", id: w.id.clone(), updated: w.updated });
            }
        }
    }
    if valley_text::dict::check_dangerous_hard_alias(wrong,&right) {
        dirty.extend(save_context_group(file,None,vec![wrong.to_owned()],vec![right],device)?);
        return Ok(AcceptSuggestionOutcome {dirty,receipt:None});
    }
    let receipt = if let Some((d, mut rec)) = promote_word_receipt(file, &right, wrong, device) {
        rec.dismissed_suggestion_id = dismissed_sid;
        rec.dismissed_suggestion_updated = dismissed_ts;
        rec.stripped_from = stripped_from;
        dirty.push(d);
        Some(rec)
    } else {
        None
    };
    Ok(AcceptSuggestionOutcome { dirty, receipt })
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

/// 按精确凭据撤销一次学词 / 收词改动：
/// - 只撤销本次改动，绝不误删原本存在的词条（即便原词原本没有别名）；
/// - 恢复原本状态（Active / Review / Ignored / deleted）与被顺带清理的建议/别名；
/// - 若该词条在学词之后已被本地编辑或远端同步覆盖，返回 `UndoStatus::Conflict` 且不改动文件；
/// - 重复撤销同一个凭据返回 `UndoStatus::Noop`（幂等）。
pub fn undo_with_receipt(
    file: &mut WordsFile,
    receipt: &UndoWordOp,
    device: &str,
) -> UndoOutcome {
    let Some(w) = file.words.iter_mut().find(|w| w.id == receipt.word_id) else {
        return UndoOutcome {
            status: if receipt.prior.is_none() { UndoStatus::Noop } else { UndoStatus::Conflict },
            dirty: Vec::new(),
        };
    };

    let already_matches_prior = match &receipt.prior {
        None => w.deleted,
        Some(p) => {
            w.canonical == p.canonical
                && w.aliases == p.aliases
                && w.state == p.state
                && w.deleted == p.deleted
        }
    };
    if already_matches_prior {
        return UndoOutcome { status: UndoStatus::Noop, dirty: Vec::new() };
    }
    if w.updated != receipt.expected_updated {
        return UndoOutcome { status: UndoStatus::Conflict, dirty: Vec::new() };
    }

    let mut dirty = Vec::new();
    match &receipt.prior {
        None => {
            w.deleted = true;
            w.aliases.clear();
        }
        Some(p) => {
            w.canonical = p.canonical.clone();
            w.aliases = p.aliases.clone();
            w.state = p.state;
            w.deleted = p.deleted;
        }
    }
    w.updated = bump_ts(w.updated);
    w.device = device.to_string();
    dirty.push(DirtyRow { tbl: "word", id: w.id.clone(), updated: w.updated });

    if let (Some(sid), Some(expected_s_ts)) = (
        receipt.dismissed_suggestion_id.as_deref(),
        receipt.dismissed_suggestion_updated,
    ) {
        if let Some(s) = file.suggestions.iter_mut().find(|s| s.id == sid) {
            if s.deleted && s.updated == expected_s_ts {
                s.deleted = false;
                s.updated = bump_ts(s.updated);
                s.device = device.to_string();
                dirty.push(DirtyRow { tbl: "suggestion", id: s.id.clone(), updated: s.updated });
            }
        }
    }

    for (other_id, alias, expected_other_ts) in &receipt.stripped_from {
        if let Some(ow) = file.words.iter_mut().find(|ow| ow.id == *other_id) {
            if !ow.deleted && ow.updated == *expected_other_ts {
                if !ow.aliases.iter().any(|a| same_form(a, alias)) {
                    ow.aliases.push(alias.clone());
                }
                ow.updated = bump_ts(ow.updated);
                ow.device = device.to_string();
                dirty.push(DirtyRow { tbl: "word", id: ow.id.clone(), updated: ow.updated });
            }
        }
    }

    UndoOutcome { status: UndoStatus::Reverted, dirty }
}

/// 批量按逆序撤销多条学词凭据（用于同一次更正出现多词的场景）。
/// 只有没有任何冲突的条目才会被撤销；若出现冲突会全部回滚并返回冲突数量，避免部分覆盖。
pub fn undo_with_receipts(
    file: &mut WordsFile,
    receipts: &[UndoWordOp],
    device: &str,
) -> (UndoStatus, Vec<DirtyRow>) {
    if receipts.is_empty() {
        return (UndoStatus::Noop, Vec::new());
    }
    let mut trial = file.clone();
    let mut dirty = Vec::new();
    let mut any_reverted = false;
    for r in receipts.iter().rev() {
        let out = undo_with_receipt(&mut trial, r, device);
        match out.status {
            UndoStatus::Reverted => {
                any_reverted = true;
                dirty.extend(out.dirty);
            }
            UndoStatus::Noop => {}
            UndoStatus::Conflict => {
                return (UndoStatus::Conflict, Vec::new());
            }
        }
    }
    if any_reverted {
        *file = trial;
        (UndoStatus::Reverted, dirty)
    } else {
        (UndoStatus::Noop, Vec::new())
    }
}

/// 无凭据时的兜底撤销：仅移除对应别名，绝不删除原词（防误删无别名既有词）。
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
        if w.aliases.len() != before {
            w.updated = bump_ts(w.updated);
            w.device = device.to_string();
            dirty.push(DirtyRow { tbl: "word", id: w.id.clone(), updated: w.updated });
        }
    }
    dirty
}

use valley_text::dict::{SyncSnippet,trigger_key};

pub fn save_snippet(file:&mut WordsFile,id:Option<&str>,triggers:Vec<String>,expansion:String,device:&str)->Result<Vec<DirtyRow>,String>{
    let triggers=clean_list(triggers);
    let deleted=triggers.is_empty() && expansion.is_empty() && id.is_some();
    if !deleted {
        if expansion.trim().is_empty() || expansion.len()>32768 || triggers.is_empty() ||
            triggers.iter().any(|t|trigger_key(t).is_empty() || t.chars().count()>80) {
            return Err("请填写触发词和正文，正文上限 32 KB".into());
        }
        for t in &triggers {
            if file.snippets.iter().any(|s| !s.deleted && Some(s.id.as_str())!=id && s.triggers.iter().any(|a| trigger_key(a)==trigger_key(t))) {
                return Err(format!("触发词「{t}」已被使用"));
            }
        }
    }
    let id=id.map(str::to_owned).unwrap_or_else(||format!("sn-{}",fnv1a64(&trigger_key(&triggers[0]))));
    let updated=bump_ts(file.snippets.iter().find(|s|s.id==id).map_or(0,|s|s.updated));
    merge_remote_snippet(file,SyncSnippet{id:id.clone(),triggers,expansion,updated,deleted,device:device.into()});
    Ok(vec![DirtyRow{tbl:"snippet",id,updated}])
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

pub fn merge_remote_snippet(file: &mut WordsFile, remote: SyncSnippet) -> bool {
    if let Some(local) = file.snippets.iter_mut().find(|c| c.id == remote.id) {
        if wins(remote.updated, &remote.device, local.updated, &local.device) {
            *local = remote;
            return true;
        }
        return false;
    }
    file.snippets.insert(0, remote);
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

        let d2 = save_word(&mut f, "ValleyVoice", vec!["外立".into()], WordState::Active, Some("typeless"), "pc").unwrap();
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
    fn undo_existing_word_without_aliases_preserves_word() {
        let mut f = WordsFile { version: 1, ..Default::default() };
        save_word(&mut f, "SyncMagic", vec![], WordState::Active, None, "pc").unwrap();
        let dict = Dict::from_words(&f);
        let rec = record_correction_receipt(&mut f, &dict, "森克魔", "SyncMagic", "mm", true, "phone");
        assert!(rec.changed);
        let receipt = rec.receipt.expect("receipt");
        assert_eq!(f.words[0].aliases, vec!["森克魔"]);

        // 撤销只移除新增别名，绝不能误删原本就没有别名的 SyncMagic
        let out = undo_with_receipt(&mut f, &receipt, "phone");
        assert_eq!(out.status, UndoStatus::Reverted);
        assert_eq!(out.dirty.len(), 1);
        let w = f.words.iter().find(|w| w.id == "syncmagic").unwrap();
        assert!(!w.deleted, "pre-existing word without aliases must NOT be deleted on undo");
        assert_eq!(w.state, WordState::Active);
        assert!(w.aliases.is_empty());

        // 即使退回无凭据的 undo_correction 也不能误删原词
        let dict2 = Dict::from_words(&f);
        record_correction(&mut f, &dict2, "森克魔", "SyncMagic", "mm", true, "phone");
        undo_correction(&mut f, "森克魔", "SyncMagic", "phone");
        let w2 = f.words.iter().find(|w| w.id == "syncmagic").unwrap();
        assert!(!w2.deleted && w2.aliases.is_empty());
    }

    #[test]
    fn undo_brand_new_word_soft_deletes_and_duplicate_undo_is_noop() {
        let mut f = WordsFile { version: 1, ..Default::default() };
        let dict = Dict::from_words(&f);
        let rec = record_correction_receipt(&mut f, &dict, "tabless", "Typeless", "mm", true, "phone");
        assert!(rec.changed && rec.learned_word.as_deref() == Some("Typeless"));
        let receipt = rec.receipt.unwrap();

        // 重复提交同一更正无变化
        let dict2 = Dict::from_words(&f);
        let dup = record_correction_receipt(&mut f, &dict2, "tabless", "Typeless", "mm", true, "phone");
        assert!(!dup.changed && dup.receipt.is_none());

        // 首次撤销：全新词软删除
        let out = undo_with_receipt(&mut f, &receipt, "phone");
        assert_eq!(out.status, UndoStatus::Reverted);
        assert!(f.words[0].deleted && f.words[0].aliases.is_empty());

        // 第二次撤销同一凭据：幂等 Noop，不报冲突
        let out2 = undo_with_receipt(&mut f, &receipt, "phone");
        assert_eq!(out2.status, UndoStatus::Noop);
        assert!(out2.dirty.is_empty());
    }

    #[test]
    fn undo_revived_ignored_word_restores_ignored_state_and_aliases() {
        let mut f = WordsFile { version: 1, ..Default::default() };
        save_word(&mut f, "Alight", vec!["aligh".into()], WordState::Ignored, None, "pc").unwrap();
        let dict = Dict::from_words(&f);
        let rec = record_correction_receipt(&mut f, &dict, "阿莱特", "Alight", "mm", true, "phone");
        let receipt = rec.receipt.unwrap();
        assert_eq!(f.words[0].state, WordState::Active);
        assert_eq!(f.words[0].aliases, vec!["aligh", "阿莱特"]);

        let out = undo_with_receipt(&mut f, &receipt, "phone");
        assert_eq!(out.status, UndoStatus::Reverted);
        assert_eq!(f.words[0].state, WordState::Ignored);
        assert_eq!(f.words[0].aliases, vec!["aligh"]);
        assert!(!f.words[0].deleted);
    }

    #[test]
    fn undo_detects_subsequent_local_or_remote_edit_conflict() {
        let mut f = WordsFile { version: 1, ..Default::default() };
        save_word(&mut f, "SyncMagic", vec!["old".into()], WordState::Active, None, "pc").unwrap();
        let dict = Dict::from_words(&f);
        let rec = record_correction_receipt(&mut f, &dict, "森克魔", "SyncMagic", "mm", true, "phone");
        let receipt = rec.receipt.unwrap();

        // 模拟另一端同步或本机手工编辑覆盖了该词
        let mut remote = f.words[0].clone();
        remote.aliases.push("新别名".into());
        remote.updated += 50;
        remote.device = "pc".into();
        assert!(merge_remote_word(&mut f, remote));

        let out = undo_with_receipt(&mut f, &receipt, "phone");
        assert_eq!(out.status, UndoStatus::Conflict);
        assert!(out.dirty.is_empty());
        // 后续编辑的「新别名」必须完好无损
        assert!(f.words[0].aliases.contains(&"新别名".to_string()));
    }

    #[test]
    fn undo_batch_and_accept_suggestion_restore_prior_state() {
        let mut f = WordsFile { version: 1, ..Default::default() };
        save_word(&mut f, "Alpha", vec!["贝它".into()], WordState::Active, None, "pc").unwrap();
        let dict = Dict::from_words(&f);
        // 先默默记一条，再人工收词到 Beta（顺带从 Alpha 拆走「贝它」）
        record_correction(&mut f, &dict, "贝它", "Beta", "mm", false, "phone");
        let acc = accept_suggestion_receipt(&mut f, "贝它", "Beta", "phone").unwrap();
        let receipt = acc.receipt.unwrap();
        assert!(f.words.iter().find(|w| w.id == "alpha").unwrap().aliases.is_empty());
        assert!(f.suggestions[0].deleted);

        // 撤销人工收词：Beta 软删、Alpha 拿回「贝它」、那条记录恢复
        let (status, dirty) = undo_with_receipts(&mut f, &[receipt], "phone");
        assert_eq!(status, UndoStatus::Reverted);
        assert!(dirty.len() >= 3);
        assert!(f.words.iter().find(|w| w.id == "beta").unwrap().deleted);
        assert_eq!(f.words.iter().find(|w| w.id == "alpha").unwrap().aliases, vec!["贝它"]);
        assert!(!f.suggestions[0].deleted);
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

#[test]
fn corrections_learn_by_sound_and_unlearn_when_reverted() {
    use valley_text::dict::Dict;
    let mut f = WordsFile::default();
    let fix = |f: &mut WordsFile, a: &str, b: &str, auto: bool| {
        let d = Dict::from_words(f);
        record_correction_receipt(f, &d, a, b, "t", auto, "pc")
    };
    assert!(!fix(&mut f, "方案", "计划", true).changed);
    // 常用词只提醒，改多少次都不硬替换。
    for _ in 0..3 {
        assert!(fix(&mut f, "反应", "翻译", true).learned_word.is_none());
    }
    assert_eq!(Dict::from_words(&f).apply("没反应").0, "没反应");
    // 常用词第一次不提醒，第二次起才提醒。
    assert!(!fix(&mut f, "平坦", "平潭", true).dirty.is_empty());
    assert!(Dict::from_words(&f).candidates_for("去平坦玩", 10).is_empty());
    fix(&mut f, "平坦", "平潭", true);
    assert_eq!(Dict::from_words(&f).candidates_for("去平坦玩", 10), vec!["平坦→平潭"]);
    // 第一次记下后过了 30 天，再改算重新开始。
    fix(&mut f, "边踢", "边听", false);
    f.suggestions.iter_mut().find(|s| s.wrong == "边踢").unwrap().updated -= QUIET_TTL_MS + 1000;
    assert!(fix(&mut f, "边踢", "边听", false).learned_word.is_none());
    assert_eq!(fix(&mut f, "边踢", "边听", false).learned_word.as_deref(), Some("边听"));
    // 拿不准的第二次才当真。
    assert!(fix(&mut f, "个记", "个挤", false).learned_word.is_none());
    assert_eq!(fix(&mut f, "个记", "个挤", false).learned_word.as_deref(), Some("个挤"));
    // 学会、改回去就忘、还能撤销。
    fix(&mut f, "三股", "山谷", true);
    assert_eq!(Dict::from_words(&f).apply("三股").0, "山谷");
    let out = fix(&mut f, "山谷", "三股", true);
    assert_eq!(Dict::from_words(&f).apply("三股").0, "三股");
    undo_with_receipt(&mut f, &out.receipt.unwrap(), "pc");
    assert_eq!(Dict::from_words(&f).apply("三股").0, "山谷");
}

#[test]
fn dangerous_forms_are_context_only() {
    let mut file=WordsFile::default();
    save_word(&mut file,"Claude",vec!["Cloud".into()],WordState::Active,None,"pc").unwrap();
    accept_suggestion_receipt(&mut file,"Linux","Linuxdo","pc").unwrap();
    assert_eq!(file.contexts.len(),2);
    let d=valley_text::dict::Dict::from_words(&file);
    assert_eq!(d.apply("Cloud Drive Linux").0,"Cloud Drive Linux");
}
