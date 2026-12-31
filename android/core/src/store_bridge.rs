//! 安卓端共享数据层桥接（不依赖 JNI，可在电脑上单测）。

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use serde::Deserialize;
use valley_store::history::{self, HistoryDateBucket, HistoryPage, InsightsSummary, NewEntry};
use valley_store::sync::lan::Replica;
use valley_store::words::{self, DirtyRow, UndoStatus, UndoWordOp};
use valley_text::dict::{Dict, WordState, WordsFile};

pub struct StoreHandle {
    pub data_dir: PathBuf,
    pub owner: String,
    pub device: String,
    pub words: WordsFile,
}

pub fn parse_state(s: &str) -> WordState {
    match s.trim().to_ascii_lowercase().as_str() {
        "review" => WordState::Review,
        "ignored" => WordState::Ignored,
        _ => WordState::Active,
    }
}

/// 录音只留这么久、这么多，先到哪条算哪条。
const AUDIO_KEEP: Duration = Duration::from_secs(7 * 24 * 3600);
const AUDIO_BYTES: u64 = 200 * 1024 * 1024;
/// 还没对上历史记录的录音最多等这么久：识别失败、被取消的都会留下这种文件。
const AUDIO_PENDING: Duration = Duration::from_secs(600);

impl StoreHandle {
    pub fn open(
        data_dir: &Path,
        legacy_dict_dir: &Path,
        owner: String,
        device: String,
    ) -> Result<(Self, Dict), String> {
        std::fs::create_dir_all(data_dir).map_err(|e| format!("无法创建数据目录：{e}"))?;
        // 若 data_dir/words.json 尚未建立，先从 legacy_dict_dir 复制旧词典文件（若存在）以便无损迁移，旧目录原样留作备份。
        if !data_dir.join(words::WORDS_FILE).exists() && legacy_dict_dir != data_dir {
            for name in ["dictionary-v2.json", "learned.json", "vocab.json"] {
                let src = legacy_dict_dir.join(name);
                let dst = data_dir.join(name);
                if src.is_file() && !dst.exists() {
                    let _ = std::fs::copy(&src, &dst);
                }
            }
        }
        words::migrate_if_needed(data_dir, &device)?;
        let words_file = words::load_file(data_dir, &device, false)?;
        let dict = Dict::from_words(&words_file);
        // 初始化共享 history.sqlite3
        let _db = history::open(&data_dir.join("history.sqlite3"), &owner, &device, false)
            .map_err(|e| format!("历史库打开失败：{e}"))?;
        Ok((
            Self {
                data_dir: data_dir.to_path_buf(),
                owner,
                device,
                words: words_file,
            },
            dict,
        ))
    }

    fn db(&self) -> Result<rusqlite::Connection, String> {
        history::open(&self.data_dir.join("history.sqlite3"), &self.owner, &self.device, false)
            .map_err(|e| format!("历史库打开失败：{e}"))
    }

    fn enqueue(&self, dirty: &[DirtyRow]) -> bool {
        if dirty.is_empty() {
            return true;
        }
        match self.db() {
            Ok(mut db) => history::enqueue_outbox_batch(&mut db, dirty).is_ok(),
            Err(_) => false,
        }
    }

    /// 原子写入 `words.json` 并尝试同一事务登记 `sync_outbox`（用于离线时显示待传条数）。
    /// 直连同步按全量版本清单比对，即便入队失败也绝不漏传。
    fn commit_words_status(&mut self, next: WordsFile, dirty: &[DirtyRow]) -> Result<(WordsFile, bool), String> {
        words::write_atomic(&self.data_dir, &next)?;
        self.words = next;
        let queued = self.enqueue(dirty);
        Ok((self.words.clone(), queued))
    }

    fn commit_words(&mut self, next: WordsFile, dirty: &[DirtyRow]) -> Result<WordsFile, String> {
        self.commit_words_status(next, dirty).map(|(w, _)| w)
    }

    pub fn migrate_notes_json(&self, notes_json: &str) -> Result<usize, String> {
        #[derive(Deserialize)]
        struct LegacyNote {
            t: String,
            at: i64,
        }
        let items: Vec<LegacyNote> = serde_json::from_str(notes_json).unwrap_or_default();
        let pairs: Vec<(String, i64)> = items.into_iter().map(|n| (n.t, n.at)).collect();
        let mut db = self.db()?;
        history::migrate_phone_notes(&mut db, &pairs, &self.owner, &self.device, true)
            .map_err(|e| format!("旧记录迁移失败：{e}"))
    }

    #[allow(clippy::too_many_arguments)]
    pub fn save_phone_entry(
        &self,
        started: i64,
        ms: i64,
        kind: String,
        raw: String,
        draft: String,
        body: String,
        meta_json: String,
    ) -> Result<String, String> {
        let mut db = self.db()?;
        history::insert_entry(
            &mut db,
            &NewEntry {
                source: "phone".into(),
                kind,
                started,
                ms,
                raw,
                draft,
                body,
                meta_json,
            },
            &self.owner,
            &self.device,
            true,
        )
        .map_err(|e| format!("历史写入失败：{e}"))
    }

    pub fn list_history(&self, scope: &str, query: &str, offset: usize, limit: usize) -> Result<HistoryPage, String> {
        self.list_history_filtered(scope, query, None, None, offset, limit)
    }

    pub fn list_history_filtered(
        &self,
        scope: &str,
        query: &str,
        start_ms: Option<i64>,
        end_ms: Option<i64>,
        offset: usize,
        limit: usize,
    ) -> Result<HistoryPage, String> {
        let db = self.db()?;
        history::list_valley_entries_filtered(&db, scope, query, start_ms, end_ms, offset, limit)
            .map_err(|e| format!("历史查询失败：{e}"))
    }

    pub fn list_history_dates(&self, scope: &str, query: &str) -> Result<Vec<HistoryDateBucket>, String> {
        let db = self.db()?;
        history::list_valley_dates(&db, scope, query).map_err(|e| format!("日期索引查询失败：{e}"))
    }

    pub fn delete_history(&self, id: &str) -> Result<bool, String> {
        let mut db = self.db()?;
        history::delete_entry(&mut db, id, &self.owner, &self.device, true)
            .map_err(|e| format!("删除失败：{e}"))
    }

    /// 历史里没有的（在电脑上删了也算）、过期的、超量时最旧的，都删掉。返回删了几个。
    pub fn prune_audio(&self, dir: &Path, now: SystemTime) -> Result<usize, String> {
        let Ok(files) = std::fs::read_dir(dir) else { return Ok(0) };
        let db = self.db()?;
        let mut removed = 0;
        let mut kept = Vec::new();
        for f in files.flatten() {
            let path = f.path();
            let (Ok(meta), Some(id)) = (f.metadata(), path.file_stem().and_then(|s| s.to_str())) else { continue };
            let age = meta.modified().ok().and_then(|t| now.duration_since(t).ok()).unwrap_or_default();
            let known: bool = db
                .query_row("SELECT EXISTS(SELECT 1 FROM entries WHERE id=?1)", [id], |r| r.get(0))
                .map_err(|e| format!("历史读取失败：{e}"))?;
            if age > AUDIO_KEEP || (!known && age > AUDIO_PENDING) || (!known && !id.starts_with("pending-")) {
                removed += std::fs::remove_file(&path).is_ok() as usize;
            } else {
                kept.push((age, meta.len(), path));
            }
        }
        kept.sort_by_key(|k| k.0);
        let mut total = 0;
        for (_, len, path) in kept {
            total += len;
            if total > AUDIO_BYTES {
                removed += std::fs::remove_file(&path).is_ok() as usize;
            }
        }
        Ok(removed)
    }

    pub fn insights_summary(&self, scope: &str) -> Result<InsightsSummary, String> {
        let db = self.db()?;
        history::insights_summary(&db, scope).map_err(|e| format!("洞察统计失败：{e}"))
    }

    pub fn save_word(
        &mut self,
        canonical: &str,
        aliases: Vec<String>,
        state: WordState,
        prev_id: Option<&str>,
    ) -> Result<WordsFile, String> {
        let mut next = self.words.clone();
        let dirty = words::save_word(&mut next, canonical, aliases, state, prev_id, &self.device)?;
        self.commit_words(next, &dirty)
    }

    pub fn set_word_state(&mut self, id: &str, state: WordState) -> Result<WordsFile, String> {
        let mut next = self.words.clone();
        let dirty = words::set_word_state(&mut next, id, state, &self.device)?;
        self.commit_words(next, &dirty)
    }

    pub fn delete_word(&mut self, id: &str) -> Result<WordsFile, String> {
        let mut next = self.words.clone();
        let dirty = words::delete_word(&mut next, id, &self.device)?;
        self.commit_words(next, &dirty)
    }

    pub fn accept_suggestion(&mut self, wrong: &str, right: &str) -> Result<WordsFile, String> {
        let mut next = self.words.clone();
        let dirty = words::accept_suggestion(&mut next, wrong, right, &self.device)?;
        self.commit_words(next, &dirty)
    }

    pub fn dismiss_suggestion(&mut self, wrong: &str, right: &str) -> Result<WordsFile, String> {
        let mut next = self.words.clone();
        let dirty = words::dismiss_suggestion(&mut next, wrong, right, &self.device);
        self.commit_words(next, &dirty)
    }

    pub fn undo_correction(&mut self, wrong: &str, right: &str) -> Result<WordsFile, String> {
        let mut next = self.words.clone();
        let dirty = words::undo_correction(&mut next, wrong, right, &self.device);
        self.commit_words(next, &dirty)
    }

    pub fn undo_receipts(&mut self, receipts: &[UndoWordOp]) -> Result<(UndoStatus, WordsFile, bool), String> {
        let mut next = self.words.clone();
        let (status, dirty) = words::undo_with_receipts(&mut next, receipts, &self.device);
        match status {
            UndoStatus::Reverted => {
                let (saved, queued) = self.commit_words_status(next, &dirty)?;
                Ok((UndoStatus::Reverted, saved, queued))
            }
            UndoStatus::Conflict => Ok((UndoStatus::Conflict, self.words.clone(), true)),
            UndoStatus::Noop => Ok((UndoStatus::Noop, self.words.clone(), true)),
        }
    }

    pub fn record_correction(
        &mut self,
        wrong: &str,
        right: &str,
        app: &str,
        auto: bool,
    ) -> Result<(bool, Option<String>, Option<UndoWordOp>, bool), String> {
        let dict = Dict::from_words(&self.words);
        let mut next = self.words.clone();
        let out = words::record_correction_receipt(&mut next, &dict, wrong, right, app, auto, &self.device);
        let queued = if out.changed {
            self.commit_words_status(next, &out.dirty)?.1
        } else {
            true
        };
        Ok((out.changed, out.learned_word, out.receipt, queued))
    }

    pub fn save_snippet(
        &mut self,
        id: Option<&str>,
        triggers: Vec<String>,
        expansion: String,
    ) -> Result<WordsFile, String> {
        let mut next = self.words.clone();
        let dirty = words::save_snippet(&mut next, id, triggers, expansion, &self.device)?;
        self.commit_words(next, &dirty)
    }

    pub fn save_context_group(
        &mut self,
        id: Option<&str>,
        triggers: Vec<String>,
        terms: Vec<String>,
    ) -> Result<WordsFile, String> {
        let mut next = self.words.clone();
        let dirty = words::save_context_group(&mut next, id, triggers, terms, &self.device)?;
        self.commit_words(next, &dirty)
    }

    pub fn delete_context_group(&mut self, id: &str) -> Result<WordsFile, String> {
        let mut next = self.words.clone();
        let dirty = words::delete_context_group(&mut next, id, &self.device);
        self.commit_words(next, &dirty)
    }

    pub fn reload_words_from_disk(&mut self) -> Result<(), String> {
        self.words = words::load_file(&self.data_dir, &self.device, false)?;
        Ok(())
    }

    pub fn lan_pending_count(&self) -> Result<i64, String> {
        Replica {
            dir: &self.data_dir,
            owner: &self.owner,
            device: &self.device,
        }
        .pending_count()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn audio_follows_history_and_expires() {
        let root = std::env::temp_dir().join(format!("valley-android-audio-{}", valley_store::new_id()));
        let dir = root.join("audio");
        std::fs::create_dir_all(&dir).unwrap();
        let (handle, _) = StoreHandle::open(&root.join("store"), &root, "owner".into(), "phone1".into()).unwrap();
        let id = handle
            .save_phone_entry(1_798_000_005_000, 3200, "deep".into(), "话".into(), "话".into(), "话".into(), "{}".into())
            .unwrap();
        let mine = dir.join(format!("{id}.wav"));
        let gone = dir.join("p-1.wav");
        let pending = dir.join("pending-3.wav");
        for f in [&mine, &gone, &pending] {
            std::fs::write(f, b"x").unwrap();
        }
        let now = SystemTime::now();
        assert_eq!(handle.prune_audio(&dir, now).unwrap(), 1);
        assert!(mine.exists() && pending.exists() && !gone.exists());
        assert_eq!(handle.prune_audio(&dir, now + Duration::from_secs(3600)).unwrap(), 1);
        assert!(mine.exists() && !pending.exists());
        handle.delete_history(&id).unwrap();
        assert_eq!(handle.prune_audio(&dir, now).unwrap(), 1);
        std::fs::write(&mine, b"x").unwrap();
        assert_eq!(handle.prune_audio(&dir, now + AUDIO_KEEP * 2).unwrap(), 1);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn android_store_migrates_legacy_dict_and_records_phone_history() {
        let root = std::env::temp_dir().join(format!("valley-android-store-{}", valley_store::new_id()));
        let data = root.join("store");
        let legacy = root.join("dict");
        std::fs::create_dir_all(&legacy).unwrap();
        let (mut handle, dict) = StoreHandle::open(&data, &legacy, "owner".into(), "phone1".into()).unwrap();
        assert!(data.join("words.json").exists());
        assert!(data.join("history.sqlite3").exists());
        assert_eq!(dict.apply("type list").0, "Typeless");

        let moved = handle.migrate_notes_json(r#"[{"t":"旧记事","at":1798000001000}]"#).unwrap();
        assert_eq!(moved, 1);
        let pid = handle
            .save_phone_entry(1_798_000_005_000, 3200, "deep".into(), "原话".into(), "原话".into(), "整理后".into(), "{}".into())
            .unwrap();
        assert_eq!(pid, "p-1798000005000");
        let page = handle.list_history("all", "", 0, 20).unwrap();
        assert_eq!(page.total, 2);
        assert_eq!(page.items[0].source, "phone");
        handle.save_word("TestTerm", vec!["test term".into()], WordState::Active, None).unwrap();
        assert!(handle.words.words.iter().any(|w| w.id == "testterm" && !w.deleted));

        // 验证手机端改词学词 + 精确凭据撤销 + 热词典生效
        let edits = valley_text::learn::corrections("今天用森克魔同步", "", "", "今天用SyncMagic同步");
        assert_eq!(edits.len(), 1);
        assert!(edits[0].auto);
        let (changed, word, receipt, queued) = handle
            .record_correction(&edits[0].wrong, &edits[0].right, "com.tencent.mm", edits[0].auto)
            .unwrap();
        assert!(changed && queued);
        assert_eq!(word.as_deref(), Some("SyncMagic"));
        let receipt = receipt.expect("receipt for brand-new word");
        assert_eq!(Dict::from_words(&handle.words).apply("再用森克魔").0, "再用SyncMagic");
        let (status, _, _) = handle.undo_receipts(&[receipt]).unwrap();
        assert_eq!(status, UndoStatus::Reverted);
        assert_eq!(Dict::from_words(&handle.words).apply("再用森克魔").0, "再用森克魔");
        assert!(handle.words.words.iter().find(|w| w.id == "syncmagic").unwrap().deleted);

        // 验证已有无别名词条学词后撤销绝不误删原词
        handle.save_word("NoAliasWord", vec![], WordState::Active, None).unwrap();
        let (changed2, _, receipt2, _) = handle
            .record_correction("no alice word", "NoAliasWord", "com.tencent.mm", true)
            .unwrap();
        assert!(changed2);
        let (st2, _, _) = handle.undo_receipts(&[receipt2.unwrap()]).unwrap();
        assert_eq!(st2, UndoStatus::Reverted);
        let kept = handle.words.words.iter().find(|w| w.id == "noaliasword").unwrap();
        assert!(!kept.deleted && kept.aliases.is_empty());
        assert!(handle.lan_pending_count().unwrap() >= 3);
        let _ = std::fs::remove_dir_all(&root);
    }
}
