//! 个人词典与纠错学习存储（桌面端薄封装，核心数据模型与持久化复用 `valley-store::words`）：
//! - 统一存储为数据目录下的 `words.json`（词条 + 语境提示组 + 待确认建议）。
//! - 首次启动若 `words.json` 不存在，自动从旧三文件 `dictionary-v2.json` / `learned.json` / `vocab.json` 迁移，旧文件原样留作备份。
//! - 任何增删改均原子写盘、立即重建内存匹配器（免重启），并登记 `sync_outbox` 供跨设备同步。

use std::collections::VecDeque;
use std::sync::{OnceLock, RwLock};

pub use valley_store::words::{UndoStatus, UndoWordOp};
pub use valley_text::dict::{
    AliasEntry, ContextGroup, Dict, LearnedEntry, LearnedStore, Matcher, PreviewPart, Suggestion,
    SyncContextGroup, SyncSuggestion, Vocab, WordEntry, WordState, WordsFile,
};
pub use valley_text::phonetic::{levenshtein_ascii, norm_key, phonetic_skeleton};

struct State {
    load_error: Option<String>,
    file: WordsFile,
    dict: Dict,
    /// 最近几次学词/收词凭据，供桌面端点「撤销」时精确恢复（不误删已有词、检测后续编辑冲突）。
    recent_receipts: VecDeque<((String, String), UndoWordOp)>,
}

impl Default for State {
    fn default() -> Self {
        let file = WordsFile {
            version: 1,
            ..Default::default()
        };
        let dict = Dict::from_words(&file);
        Self {
            load_error: None,
            file,
            dict,
            recent_receipts: VecDeque::new(),
        }
    }
}

impl State {
    fn remember_receipt(&mut self, wrong: &str, right: &str, receipt: UndoWordOp) {
        let key = (norm_key(wrong), norm_key(right));
        self.recent_receipts.retain(|(k, _)| k != &key);
        self.recent_receipts.push_back((key, receipt));
        while self.recent_receipts.len() > 24 {
            self.recent_receipts.pop_front();
        }
    }

    fn take_receipt(&mut self, wrong: &str, right: &str) -> Option<UndoWordOp> {
        let key = (norm_key(wrong), norm_key(right));
        let pos = self.recent_receipts.iter().rposition(|(k, _)| k == &key)?;
        self.recent_receipts.remove(pos).map(|(_, r)| r)
    }

    fn rebuild(&mut self) {
        self.dict = Dict::from_words(&self.file);
    }

    fn ensure_loaded(&self) -> Result<(), String> {
        match &self.load_error {
            Some(e) => Err(e.clone()),
            None => Ok(()),
        }
    }

    fn commit(&mut self, next: WordsFile, dirty: &[valley_store::words::DirtyRow]) -> Result<(), String> {
        self.ensure_loaded()?;
        valley_store::words::write_atomic(&crate::config::dir(), &next)?;
        self.file = next;
        self.rebuild();
        if !dirty.is_empty() {
            crate::history::enqueue_outbox(dirty);
            crate::sync::trigger_after(std::time::Duration::from_secs(2));
        }
        Ok(())
    }
}

static STATE: OnceLock<RwLock<State>> = OnceLock::new();

fn cell() -> &'static RwLock<State> {
    STATE.get_or_init(|| RwLock::new(State::default()))
}

fn device_id() -> String {
    crate::config::identity().1
}

/// 正式版启动时调用（在 `config::ensure_identity` 之后、`init` 之前）：
/// 若 `words.json` 不存在，则从旧三文件无损转换一份（旧文件不删除）。
/// 不放进 `init`：黄金回放也会调 `init`，不能往词典快照目录里写文件。
pub fn prepare_files() -> Result<(), String> {
    valley_store::words::migrate_if_needed(&crate::config::dir(), &device_id())?;
    Ok(())
}

pub fn init() {
    let mut st = cell().write().unwrap();
    match valley_store::words::load_file(&crate::config::dir(), &device_id(), true) {
        Ok(file) => {
            st.file = file;
            st.load_error = None;
        }
        Err(e) => {
            st.file = WordsFile::default();
            st.load_error = Some(e);
        }
    }
    st.rebuild();
}

/// 局域网合并仅在本地落盘时持写锁，收发数据在锁外完成。
pub(crate) fn exchange_lan(
    replica: &valley_store::sync::lan::Replica<'_>,
    incoming: valley_store::sync::lan::Delta,
) -> Result<(valley_store::sync::SyncReport, valley_store::sync::lan::Delta), String> {
    let mut st = cell().write().unwrap();
    st.ensure_loaded()?;
    let result = replica.exchange(incoming)?;
    if result.0.words_changed {
        st.file = valley_store::words::load_file(replica.dir, replica.device, false)?;
        st.rebuild();
    }
    Ok(result)
}

/// 云同步拉取更新 `words.json` 后调用，免重启热重建词典匹配器。
#[allow(dead_code)]
pub fn reload_from_disk() -> Result<WordsFile, String> {
    let mut st = cell().write().unwrap();
    let file = valley_store::words::load_file(&crate::config::dir(), &device_id(), false)?;
    st.file = file.clone();
    st.load_error = None;
    st.rebuild();
    Ok(file)
}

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

pub fn terms_in(text: &str) -> Vec<String> {
    cell().read().unwrap().dict.terms_in(text)
}

pub fn preview(text: &str) -> Vec<PreviewPart> {
    cell().read().unwrap().dict.preview(text)
}

pub fn get_words() -> Result<WordsFile, String> {
    let st = cell().read().unwrap();
    st.ensure_loaded()?;
    Ok(st.file.clone())
}

pub fn save_word(
    canonical: &str,
    aliases: Vec<String>,
    state: WordState,
    prev_id: Option<&str>,
) -> Result<WordsFile, String> {
    let mut st = cell().write().unwrap();
    st.ensure_loaded()?;
    let mut next = st.file.clone();
    let dirty = valley_store::words::save_word(&mut next, canonical, aliases, state, prev_id, &device_id())?;
    st.commit(next, &dirty)?;
    Ok(st.file.clone())
}

pub fn set_word_state(id: &str, state: WordState) -> Result<WordsFile, String> {
    let mut st = cell().write().unwrap();
    st.ensure_loaded()?;
    let mut next = st.file.clone();
    let dirty = valley_store::words::set_word_state(&mut next, id, state, &device_id())?;
    st.commit(next, &dirty)?;
    Ok(st.file.clone())
}

pub fn delete_word(id: &str) -> Result<WordsFile, String> {
    let mut st = cell().write().unwrap();
    st.ensure_loaded()?;
    let mut next = st.file.clone();
    let dirty = valley_store::words::delete_word(&mut next, id, &device_id())?;
    st.commit(next, &dirty)?;
    Ok(st.file.clone())
}

pub fn record_correction(
    wrong: &str,
    right: &str,
    app: &str,
    auto: bool,
) -> Result<(bool, Option<String>, Option<UndoWordOp>), String> {
    let mut st = cell().write().unwrap();
    st.ensure_loaded()?;
    let mut next = st.file.clone();
    let out =
        valley_store::words::record_correction_receipt(&mut next, &st.dict, wrong, right, app, auto, &device_id());
    if out.changed {
        st.commit(next, &out.dirty)?;
        if let Some(ref rec) = out.receipt {
            st.remember_receipt(wrong, right, rec.clone());
        }
    }
    Ok((out.changed, out.learned_word, out.receipt))
}

pub fn accept_suggestion(wrong: &str, right: &str) -> Result<WordsFile, String> {
    let mut st = cell().write().unwrap();
    st.ensure_loaded()?;
    let mut next = st.file.clone();
    let out = valley_store::words::accept_suggestion_receipt(&mut next, wrong, right, &device_id())?;
    st.commit(next, &out.dirty)?;
    if let Some(rec) = out.receipt {
        st.remember_receipt(wrong, right, rec);
    }
    Ok(st.file.clone())
}

pub fn dismiss_suggestion(wrong: &str, right: &str) -> Result<WordsFile, String> {
    let mut st = cell().write().unwrap();
    st.ensure_loaded()?;
    let mut next = st.file.clone();
    let dirty = valley_store::words::dismiss_suggestion(&mut next, wrong, right, &device_id());
    st.commit(next, &dirty)?;
    Ok(st.file.clone())
}

pub fn undo_receipts(receipts: &[UndoWordOp]) -> Result<WordsFile, String> {
    let mut st = cell().write().unwrap();
    st.ensure_loaded()?;
    let mut next = st.file.clone();
    let (status, dirty) = valley_store::words::undo_with_receipts(&mut next, receipts, &device_id());
    match status {
        UndoStatus::Reverted => {
            st.commit(next, &dirty)?;
            Ok(st.file.clone())
        }
        UndoStatus::Noop => Ok(st.file.clone()),
        UndoStatus::Conflict => Err("该词条在之后已被修改，请到词典中确认".into()),
    }
}

pub fn undo_correction(wrong: &str, right: &str) -> Result<WordsFile, String> {
    let mut st = cell().write().unwrap();
    st.ensure_loaded()?;
    let mut next = st.file.clone();
    if let Some(receipt) = st.take_receipt(wrong, right) {
        let out = valley_store::words::undo_with_receipt(&mut next, &receipt, &device_id());
        return match out.status {
            UndoStatus::Reverted => {
                st.commit(next, &out.dirty)?;
                Ok(st.file.clone())
            }
            UndoStatus::Noop => Ok(st.file.clone()),
            UndoStatus::Conflict => Err("该词条在之后已被修改，请到词典中确认".into()),
        };
    }
    let dirty = valley_store::words::undo_correction(&mut next, wrong, right, &device_id());
    st.commit(next, &dirty)?;
    Ok(st.file.clone())
}

pub fn save_context_group(
    id: Option<&str>,
    triggers: Vec<String>,
    terms: Vec<String>,
) -> Result<WordsFile, String> {
    let mut st = cell().write().unwrap();
    st.ensure_loaded()?;
    let mut next = st.file.clone();
    let dirty = valley_store::words::save_context_group(&mut next, id, triggers, terms, &device_id())?;
    st.commit(next, &dirty)?;
    Ok(st.file.clone())
}

pub fn delete_context_group(id: &str) -> Result<WordsFile, String> {
    let mut st = cell().write().unwrap();
    st.ensure_loaded()?;
    let mut next = st.file.clone();
    let dirty = valley_store::words::delete_context_group(&mut next, id, &device_id());
    st.commit(next, &dirty)?;
    Ok(st.file.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seed_updates_reach_unified_words_dictionary() {
        let mut file = WordsFile {
            version: 1,
            words: Vocab::builtin()
                .entries
                .into_iter()
                .map(|e| WordEntry {
                    id: norm_key(&e.canonical),
                    canonical: e.canonical,
                    aliases: e.aliases,
                    state: WordState::Active,
                    updated: 1,
                    deleted: false,
                    device: "test".into(),
                })
                .collect(),
            contexts: Vec::new(),
            suggestions: Vec::new(),
        };
        valley_store::words::save_word(&mut file, "VioRelay", vec!["BioRelay".into()], WordState::Active, None, "test").unwrap();
        let dict = Dict::from_words(&file);
        assert_eq!(dict.apply("那个BioRelay的听写模式").0, "那个VioRelay的听写模式");
        assert_eq!(dict.apply("type list 和 tablist 都改对").0, "Typeless 和 Typeless 都改对");
        assert_eq!(dict.apply("命名为山谷ready plan.md，看山谷分类的提交").0, "命名为山谷Valley plan.md，看山谷Valley的提交");
        assert_eq!(dict.apply("文件夹就叫Aligned吧").0, "文件夹就叫Aligned吧");
        assert!(dict.candidates_for("文件夹就叫Aligned吧", 12).contains(&"Alight".to_owned()));
    }

    #[test]
    fn first_correction_is_learned_and_removed_word_revives() {
        let mut file = WordsFile { version: 1, ..Default::default() };
        let dict = Dict::from_words(&file);
        let rec = valley_store::words::record_correction_receipt(&mut file, &dict, "tabless", "Typeless", "test", true, "pc");
        assert!(rec.changed && rec.learned_word.as_deref() == Some("Typeless"));
        let receipt = rec.receipt.unwrap();
        let dict = Dict::from_words(&file);
        assert_eq!(dict.apply("试一下 tabless").0, "试一下 Typeless");
        // 按凭据撤销：全新词软删除
        let undo = valley_store::words::undo_with_receipt(&mut file, &receipt, "pc");
        assert_eq!(undo.status, UndoStatus::Reverted);
        assert!(file.words[0].deleted && file.words[0].aliases.is_empty());
        assert_eq!(Dict::from_words(&file).apply("试一下 tabless").0, "试一下 tabless");
        // 同一个词再学到即复活，编号不变
        let id = file.words[0].id.clone();
        let dict = Dict::from_words(&file);
        let (ok, _, _) = valley_store::words::record_correction(&mut file, &dict, "tabless", "Typeless", "test", true, "pc");
        assert!(ok && file.words.len() == 1 && file.words[0].id == id && !file.words[0].deleted);
    }
}
