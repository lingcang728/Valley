//! 局域网直连双向差异同步：
//! - 每次同步先交换全量 `(tbl, id) -> (updated, device)` 版本清单，再双向补齐差异；
//! - 正确性完全由已落盘的版本戳与墓碑保证，中断重连天然幂等、不丢不重、不复活已删内容；
//! - `sync_outbox` 仅用于手机端离线时统计「待传条数」：`offer_with_ack` 快照本轮覆盖的版本戳，
//!   仅在 `finish_with_ack` 确认对端已落盘并返回回复后，按 `updated <= sent_updated` 在同一事务中清理，
//!   在途新改动保留不丢失。

use super::*;
use crate::history;
use std::collections::BTreeMap;
use std::path::Path;

type Key = (String, String);
type Stamp = (i64, String);
type Index = BTreeMap<Key, Stamp>;
pub type Manifest = Vec<(Key, Stamp)>;

#[derive(Serialize, Deserialize, Default, Clone, Debug)]
pub struct Delta {
    pub rows: Vec<WireRowOut>,
    pub want: Vec<Key>,
}

/// 本轮直连已覆盖的本地待传快照（仅在本地持有，不发往网络）。
#[derive(Serialize, Deserialize, Default, Clone, Debug)]
pub struct AckSnap {
    pub covered: Vec<(String, String, i64)>,
}

pub struct Replica<'a> {
    pub dir: &'a Path,
    pub owner: &'a str,
    pub device: &'a str,
}

impl Replica<'_> {
    fn open(&self) -> Result<Connection, String> {
        history::open(
            &self.dir.join("history.sqlite3"),
            self.owner,
            self.device,
            false,
        )
        .map_err(|e| e.to_string())
    }

    pub fn pending_count(&self) -> Result<i64, String> {
        let db = self.open()?;
        db.query_row("SELECT count(*) FROM sync_outbox", [], |r| r.get(0))
            .map_err(|e| e.to_string())
    }

    fn index(&self, db: &Connection, words: &WordsFile) -> Result<Index, String> {
        let mut index = Index::new();
        let mut insert = |tbl: &str, id: &str, updated: i64, device: &str| {
            let dev = if device.is_empty() {
                self.device
            } else {
                device
            };
            let item = index.entry((tbl.into(), id.into())).or_default();
            if (updated.max(1), dev) > (item.0, item.1.as_str()) {
                *item = (updated.max(1), dev.to_owned());
            }
        };
        let mut stmt = db
            .prepare(
                "SELECT id, CASE WHEN updated>0 THEN updated ELSE started+ms END, device
                 FROM entries WHERE source IN ('valley','phone')
                 UNION ALL SELECT id, updated, device FROM tombstones",
            )
            .map_err(|e| e.to_string())?;
        let mut cur = stmt.query([]).map_err(|e| e.to_string())?;
        while let Some(row) = cur.next().map_err(|e| e.to_string())? {
            insert(
                "history",
                &row.get::<_, String>(0).map_err(|e| e.to_string())?,
                row.get(1).map_err(|e| e.to_string())?,
                &row.get::<_, String>(2).map_err(|e| e.to_string())?,
            );
        }
        for w in &words.words {
            insert("word", &w.id, w.updated, &w.device);
        }
        for c in &words.snippets {insert("snippet",&c.id,c.updated,&c.device);}
        for c in &words.contexts {
            insert("context", &c.id, c.updated, &c.device);
        }
        for s in &words.suggestions {
            insert("suggestion", &s.id, s.updated, &s.device);
        }
        Ok(index)
    }

    pub fn manifest(&self) -> Result<Manifest, String> {
        let words = words::load_file(self.dir, self.device, false)?;
        Ok(self.index(&self.open()?, &words)?.into_iter().collect())
    }

    // 只在本地读事务中组织一轮响应，不持锁等待网络。
    fn select(
        &self,
        peer: Option<Manifest>,
        requested: Vec<Key>,
        capture_ack: bool,
    ) -> Result<(Delta, AckSnap), String> {
        let mut db = self.open()?;
        let tx = db.transaction().map_err(|e| e.to_string())?;
        let words = words::load_file(self.dir, self.device, false)?;
        let local = self.index(&tx, &words)?;
        let mut delta = Delta::default();
        let keys = if let Some(peer) = peer {
            let other: Index = peer.into_iter().collect();
            delta.want = other
                .iter()
                .filter(|(k, v)| local.get(*k) < Some(*v))
                .map(|(k, _)| k.clone())
                .collect();
            local
                .iter()
                .filter(|(k, v)| other.get(*k) < Some(*v))
                .map(|(k, _)| k.clone())
                .collect()
        } else {
            requested
        };
        for key in keys {
            let Some((ts, dev)) = local.get(&key) else {
                continue;
            };
            let (tbl, id) = key;
            let row = match tbl.as_str() {
                "history" => build_history_wire(&tx, &id, *ts)?,
                "word" => build_word_wire(&words, &id, *ts),
                "snippet" => words.snippets.iter().find(|s|s.id==id).map(|s|WirePayload{
                    data:(!s.deleted).then(||serde_json::json!({"triggers":s.triggers,"expansion":s.expansion})),
                    updated_at:s.updated,deleted:s.deleted,
                }),
                "context" => build_context_wire(&words, &id, *ts),
                "suggestion" => build_suggestion_wire(&words, &id, *ts),
                _ => None,
            };
            if let Some(r) = row {
                delta.rows.push(WireRowOut {
                    tbl,
                    id,
                    data: r.data,
                    updated_at: r.updated_at,
                    device_id: dev.clone(),
                    deleted: r.deleted,
                    seq: 0,
                });
            }
        }
        let mut ack = AckSnap::default();
        if capture_ack {
            let mut stmt = tx
                .prepare("SELECT tbl, id, updated FROM sync_outbox")
                .map_err(|e| e.to_string())?;
            let queued: Vec<(String, String, i64)> = stmt
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
                .map_err(|e| e.to_string())?
                .collect::<rusqlite::Result<_>>()
                .map_err(|e| e.to_string())?;
            for (tbl, id, outbox_updated) in queued {
                let covered_ts = local
                    .get(&(tbl.clone(), id.clone()))
                    .map_or(outbox_updated, |(ts, _)| (*ts).max(outbox_updated));
                ack.covered.push((tbl, id, covered_ts));
            }
        }
        Ok((delta, ack))
    }

    pub fn offer(&self, peer: Manifest) -> Result<Delta, String> {
        Ok(self.select(Some(peer), Vec::new(), false)?.0)
    }

    pub fn offer_with_ack(&self, peer: Manifest) -> Result<(Delta, AckSnap), String> {
        self.select(Some(peer), Vec::new(), true)
    }

    pub fn exchange(&self, incoming: Delta) -> Result<(SyncReport, Delta), String> {
        let report = self.apply(incoming.rows, None)?;
        Ok((report, self.select(None, incoming.want, false)?.0))
    }

    pub fn finish(&self, incoming: Delta) -> Result<SyncReport, String> {
        self.apply(incoming.rows, None)
    }

    pub fn finish_with_ack(
        &self,
        incoming: Delta,
        ack: Option<&AckSnap>,
    ) -> Result<SyncReport, String> {
        self.apply(incoming.rows, ack)
    }

    fn apply(&self, rows: Vec<WireRowOut>, ack: Option<&AckSnap>) -> Result<SyncReport, String> {
        let mut report = SyncReport::default();
        let has_ack = ack.is_some_and(|a| !a.covered.is_empty());
        if rows.is_empty() && !has_ack {
            report.pending = self.pending_count()?;
            return Ok(report);
        }
        let mut db = self.open()?;
        let tx = db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(|e| e.to_string())?;
        let mut file = if rows
            .iter()
            .any(|r| matches!(r.tbl.as_str(), "word" | "snippet" | "context" | "suggestion"))
        {
            Some(words::load_file(self.dir, self.device, false)?)
        } else {
            None
        };
        for row in rows {
            if row.id.is_empty() || row.updated_at < 1 || row.device_id.is_empty() {
                return Err("无效的直连记录".into());
            }
            match row.tbl.as_str() {
                "history" => {
                    if !(row.id.starts_with("v-") || row.id.starts_with("p-")) {
                        return Err("无法同步这条历史".into());
                    }
                    report.history_changed |= apply_remote_history(&tx, &row, self.owner)?;
                }
                "word" => {
                    report.words_changed |= apply_remote_word(file.as_mut().unwrap(), &row);
                }
                "snippet" => {
                    let mut snippet:valley_text::dict::SyncSnippet=if row.deleted {Default::default()} else {
                        serde_json::from_value(row.data.clone().ok_or("缺少快捷短语")?).map_err(|e|e.to_string())?
                    };
                    snippet.id=row.id.clone();
                    snippet.updated=row.updated_at;
                    snippet.device=row.device_id.clone();
                    snippet.deleted=row.deleted;
                    report.words_changed |= words::merge_remote_snippet(file.as_mut().unwrap(),snippet);
                }
                "context" => {
                    report.words_changed |= apply_remote_context(file.as_mut().unwrap(), &row);
                }
                "suggestion" => {
                    report.words_changed |= apply_remote_suggestion(file.as_mut().unwrap(), &row);
                }
                _ => return Err("不支持的直连数据".into()),
            }
            report.pulled += 1;
        }
        if report.words_changed {
            if let Some(ref f) = file {
                words::write_atomic(self.dir, f)?;
            }
        }
        if let Some(snap) = ack {
            for (tbl, id, sent_updated) in &snap.covered {
                tx.execute(
                    "DELETE FROM sync_outbox WHERE tbl=?1 AND id=?2 AND updated<=?3",
                    params![tbl, id, sent_updated],
                )
                .map_err(|e| e.to_string())?;
            }
        }
        report.pending = tx
            .query_row("SELECT count(*) FROM sync_outbox", [], |r| r.get(0))
            .map_err(|e| e.to_string())?;
        tx.commit().map_err(|e| e.to_string())?;
        Ok(report)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_pair(tag: &str) -> (std::path::PathBuf, std::path::PathBuf, std::path::PathBuf) {
        let root = std::env::temp_dir().join(format!("valley-lan-{tag}-{}", crate::new_id()));
        let pc = root.join("pc");
        let phone = root.join("phone");
        std::fs::create_dir_all(&pc).unwrap();
        std::fs::create_dir_all(&phone).unwrap();
        words::migrate_if_needed(&pc, "pc").unwrap();
        words::migrate_if_needed(&phone, "phone").unwrap();
        (root, pc, phone)
    }

    fn insert_hist(r: &Replica<'_>, source: &str, started: i64, body: &str, enqueue: bool) -> String {
        let mut db = r.open().unwrap();
        history::insert_entry(
            &mut db,
            &history::NewEntry {
                source: source.into(),
                kind: "deep".into(),
                started,
                ms: 2000,
                raw: body.into(),
                draft: body.into(),
                body: body.into(),
                meta_json: "{}".into(),
            },
            r.owner,
            r.device,
            enqueue,
        )
        .unwrap()
    }

    #[test]
    fn snippet_whole_only_sync_and_delete() {
        let (root,pc_dir,ph_dir)=mk_pair("snippet");
        let pc=Replica{dir:&pc_dir,owner:"u",device:"pc"};
        let phone=Replica{dir:&ph_dir,owner:"u",device:"phone"};
        let mut f=words::load_file(phone.dir,"phone",false).unwrap();
        let dirty=words::save_snippet(&mut f,None,vec!["我的邮箱".into(),"Work".into()],"x\n  y\n".into(),"phone").unwrap();
        words::write_atomic(phone.dir,&f).unwrap();
        history::enqueue_outbox_batch(&mut phone.open().unwrap(),&dirty).unwrap();
        let transfer = || {
            let (offer, ack) = phone.offer_with_ack(pc.manifest().unwrap()).unwrap();
            let (pc_rep, reply) = pc.exchange(offer).unwrap();
            let ph_rep = phone.finish_with_ack(reply, Some(&ack)).unwrap();
            (pc_rep, ph_rep)
        };
        transfer();
        assert_eq!(phone.pending_count().unwrap(),0);
        let mut f=words::load_file(pc.dir,"pc",false).unwrap();
        let dict=valley_text::dict::Dict::from_words(&f);
        assert_eq!(dict.snippet("嗯，我的邮箱？").as_deref(),Some("x\n  y\n"));
        assert!(dict.snippet("这是我的邮箱").is_none());
        assert_eq!(dict.snippet(" WORK. ").as_deref(),Some("x\n  y\n"));
        assert_eq!(dict.apply("我的邮箱").0,"我的邮箱");
        words::save_snippet(&mut f,Some(&dirty[0].id),vec![],String::new(),"pc").unwrap();
        words::write_atomic(pc.dir,&f).unwrap();
        transfer();
        assert!(words::load_file(phone.dir,"phone",false).unwrap().snippets[0].deleted);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn bidirectional_delta_excludes_typeless_and_clears_outbox_after_ack() {
        let (root, pc_dir, ph_dir) = mk_pair("basic");
        let pc = Replica { dir: &pc_dir, owner: "u", device: "pc" };
        let phone = Replica { dir: &ph_dir, owner: "u", device: "phone" };

        insert_hist(&pc, "valley", 1_798_000_001_000, "电脑一句", false);
        insert_hist(&phone, "phone", 1_798_000_002_000, "手机一句", true);
        pc.open()
            .unwrap()
            .execute(
                "INSERT INTO entries(id,source,kind,started,ms,body,has_audio)
                 VALUES('secret','typeless','voice_transcript',2,4,'private',0)",
                [],
            )
            .unwrap();
        let mut f = words::load_file(phone.dir, "phone", false).unwrap();
        let dirty = words::save_word(&mut f, "WifiTerm", vec!["外发词".into()], WordState::Active, None, "phone").unwrap();
        words::write_atomic(phone.dir, &f).unwrap();
        history::enqueue_outbox_batch(&mut phone.open().unwrap(), &dirty).unwrap();

        assert_eq!(phone.pending_count().unwrap(), 2);

        let transfer = || {
            let (offer, ack) = phone.offer_with_ack(pc.manifest().unwrap()).unwrap();
            let (pc_rep, reply) = pc.exchange(offer).unwrap();
            let ph_rep = phone.finish_with_ack(reply, Some(&ack)).unwrap();
            (pc_rep, ph_rep)
        };
        let (pc_rep, ph_rep) = transfer();
        assert!(pc_rep.history_changed && ph_rep.history_changed && pc_rep.words_changed);
        assert_eq!(ph_rep.pending, 0);
        assert_eq!(phone.pending_count().unwrap(), 0);
        assert_eq!(pc.manifest().unwrap(), phone.manifest().unwrap());
        assert_eq!(transfer().0.pulled, 0);

        // 电脑删除手机记录 -> 同步到手机且不引入 Typeless 隐私记录
        let mut db = pc.open().unwrap();
        history::delete_entry(&mut db, "p-1798000002000", "u", "pc", false).unwrap();
        drop(db);
        assert!(transfer().1.history_changed);
        let ph_db = phone.open().unwrap();
        assert_eq!(
            ph_db
                .query_row(
                    "SELECT count(*) FROM entries WHERE id IN ('secret','p-1798000002000')",
                    [],
                    |r| r.get::<_, i64>(0)
                )
                .unwrap(),
            0
        );
        drop(ph_db);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn interrupted_transfer_retry_never_loses_or_duplicates_data() {
        let (root, pc_dir, ph_dir) = mk_pair("interrupt");
        let pc = Replica { dir: &pc_dir, owner: "u", device: "pc" };
        let phone = Replica { dir: &ph_dir, owner: "u", device: "phone" };

        insert_hist(&pc, "valley", 1_798_010_001_000, "电脑原稿", false);
        for i in 0..3 {
            insert_hist(&phone, "phone", 1_798_010_010_000 + i * 1000, &format!("离线第{i}句"), true);
        }
        assert_eq!(phone.pending_count().unwrap(), 3);

        // 1) 中断发生在手机发出 offer 前（电脑未收到）：pending 保持 3，什么都不丢
        let (offer1, _dropped_ack1) = phone.offer_with_ack(pc.manifest().unwrap()).unwrap();
        assert_eq!(offer1.rows.iter().filter(|r| r.tbl == "history").count(), 3);
        assert_eq!(phone.pending_count().unwrap(), 3);

        // 2) 中断发生在电脑已落盘 exchange，但手机没收到 reply（未调用 finish_with_ack）
        let (offer2, _dropped_ack2) = phone.offer_with_ack(pc.manifest().unwrap()).unwrap();
        let (pc_rep, _lost_reply) = pc.exchange(offer2).unwrap();
        assert!(pc_rep.history_changed);
        // 电脑已收到 3 条，手机尚未收到电脑那条、pending 仍为 3
        assert_eq!(history::list_valley_entries(&pc.open().unwrap(), "all", "", 0, 20).unwrap().total, 4);
        assert_eq!(history::list_valley_entries(&phone.open().unwrap(), "all", "", 0, 20).unwrap().total, 3);
        assert_eq!(phone.pending_count().unwrap(), 3);

        // 3) 重试同步时，在途又新说了一句（p-1798010099000）
        let (offer3, ack3) = phone.offer_with_ack(pc.manifest().unwrap()).unwrap();
        // 电脑已经有前 3 条，手机不会重复发送
        assert_eq!(offer3.rows.len(), 0);
        assert_eq!(offer3.want.len(), 1);
        insert_hist(&phone, "phone", 1_798_010_099_000, "在途新增第四句", true);

        let (pc_rep3, reply3) = pc.exchange(offer3).unwrap();
        assert_eq!(pc_rep3.pulled, 0);
        let ph_rep3 = phone.finish_with_ack(reply3, Some(&ack3)).unwrap();
        assert!(ph_rep3.history_changed);
        // 前 3 条被清理，在途新增的第 4 条精确留在 outbox
        assert_eq!(ph_rep3.pending, 1);

        // 4) 补跑一轮把在途新增的第 4 条同步上去，两端完全一致且无重复
        let (offer4, ack4) = phone.offer_with_ack(pc.manifest().unwrap()).unwrap();
        assert_eq!(offer4.rows.len(), 1);
        let (pc_rep4, reply4) = pc.exchange(offer4).unwrap();
        let ph_rep4 = phone.finish_with_ack(reply4, Some(&ack4)).unwrap();
        assert!(pc_rep4.history_changed);
        assert_eq!(ph_rep4.pending, 0);
        assert_eq!(pc.manifest().unwrap(), phone.manifest().unwrap());
        assert_eq!(history::list_valley_entries(&pc.open().unwrap(), "all", "", 0, 20).unwrap().total, 5);
        assert_eq!(history::list_valley_entries(&phone.open().unwrap(), "all", "", 0, 20).unwrap().total, 5);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn concurrent_edits_and_deletes_converge_without_resurrecting_tombstones() {
        let (root, pc_dir, ph_dir) = mk_pair("conflict");
        let pc = Replica { dir: &pc_dir, owner: "u", device: "pc" };
        let phone = Replica { dir: &ph_dir, owner: "u", device: "phone" };

        let sync = || {
            let (offer, ack) = phone.offer_with_ack(pc.manifest().unwrap()).unwrap();
            let (_, reply) = pc.exchange(offer).unwrap();
            phone.finish_with_ack(reply, Some(&ack)).unwrap();
        };

        // 初始两端同步一条历史 + 一个词条
        let hid = insert_hist(&pc, "valley", 1_798_020_001_000, "共享记录", false);
        let mut wf = words::load_file(pc.dir, "pc", false).unwrap();
        words::save_word(&mut wf, "SharedTerm", vec!["共享词".into()], WordState::Active, None, "pc").unwrap();
        words::write_atomic(pc.dir, &wf).unwrap();
        sync();
        assert_eq!(pc.manifest().unwrap(), phone.manifest().unwrap());

        // 手机离线删除历史与词条（时间晚于初始版本），电脑仍保留旧版本
        history::delete_entry(&mut phone.open().unwrap(), &hid, "u", "phone", true).unwrap();
        let mut ph_wf = words::load_file(phone.dir, "phone", false).unwrap();
        let dirty = words::delete_word(&mut ph_wf, "sharedterm", "phone").unwrap();
        words::write_atomic(phone.dir, &ph_wf).unwrap();
        history::enqueue_outbox_batch(&mut phone.open().unwrap(), &dirty).unwrap();

        // 连续同步两轮：已删除的历史与词条必须在两端保持删除，绝不复活
        sync();
        sync();
        assert_eq!(pc.manifest().unwrap(), phone.manifest().unwrap());
        assert_eq!(phone.pending_count().unwrap(), 0);
        assert_eq!(history::list_valley_entries(&pc.open().unwrap(), "all", "", 0, 20).unwrap().total, 0);
        assert_eq!(history::list_valley_entries(&phone.open().unwrap(), "all", "", 0, 20).unwrap().total, 0);
        let pc_wf = words::load_file(pc.dir, "pc", false).unwrap();
        assert!(pc_wf.words.iter().find(|w| w.id == "sharedterm").unwrap().deleted);
        let _ = std::fs::remove_dir_all(root);
    }
}
