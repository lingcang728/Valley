//! 直连时先交换版本，再传差异。没有独立的确认队列，已落盘的 (updated, device)
//! 就是下一次比较的依据。云端游标、退避时间和待传队列不在这里修改。
use super::*;
use std::collections::BTreeMap;

type Key = (String, String);
type Stamp = (i64, String);
type Index = BTreeMap<Key, Stamp>;
pub type Manifest = Vec<(Key, Stamp)>;

#[derive(Serialize, Deserialize, Default)]
pub struct Delta {
    rows: Vec<WireRowOut>,
    want: Vec<Key>,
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
                "SELECT id, CASE WHEN updated>0 THEN updated ELSE started+ms END,device
             FROM entries WHERE source IN ('valley','phone')
             UNION ALL SELECT id,updated,device FROM tombstones",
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
    fn select(&self, peer: Option<Manifest>, requested: Vec<Key>) -> Result<Delta, String> {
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
        Ok(delta)
    }

    pub fn offer(&self, peer: Manifest) -> Result<Delta, String> {
        self.select(Some(peer), Vec::new())
    }

    pub fn exchange(&self, incoming: Delta) -> Result<(SyncReport, Delta), String> {
        let report = self.apply(incoming.rows)?;
        Ok((report, self.select(None, incoming.want)?))
    }

    pub fn finish(&self, incoming: Delta) -> Result<SyncReport, String> {
        self.apply(incoming.rows)
    }

    fn apply(&self, rows: Vec<WireRowOut>) -> Result<SyncReport, String> {
        let mut report = SyncReport::default();
        if rows.is_empty() {
            return Ok(report);
        }
        let mut db = self.open()?;
        let tx = db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(|e| e.to_string())?;
        let mut file = words::load_file(self.dir, self.device, false)?;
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
                "word" => report.words_changed |= apply_remote_word(&mut file, &row),
                "context" => report.words_changed |= apply_remote_context(&mut file, &row),
                "suggestion" => report.words_changed |= apply_remote_suggestion(&mut file, &row),
                _ => return Err("不支持的直连数据".into()),
            }
            report.pulled += 1;
        }
        if report.words_changed {
            words::write_atomic(self.dir, &file)?;
        }
        tx.commit().map_err(|e| e.to_string())?;
        Ok(report)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bidirectional_delta_preserves_cloud_queue_and_excludes_typeless() {
        let root = std::env::temp_dir().join(crate::new_id());
        let a = Replica {
            dir: &root.join("pc"),
            owner: "u",
            device: "pc",
        };
        let b = Replica {
            dir: &root.join("phone"),
            owner: "u",
            device: "phone",
        };
        for r in [&a, &b] {
            std::fs::create_dir_all(r.dir).unwrap();
            words::migrate_if_needed(r.dir, r.device).unwrap();
            let db = r.open().unwrap();
            db.execute(
                "INSERT INTO entries(id,source,kind,started,ms,body,updated,device,has_audio)
                VALUES(?1,?2,'deep',1000,3000,'ok',5000,?3,0)",
                params![
                    if r.device == "pc" { "v-1" } else { "p-2" },
                    if r.device == "pc" { "valley" } else { "phone" },
                    r.device
                ],
            )
            .unwrap();
            db.execute("INSERT INTO sync_outbox VALUES('history','pending',10)", [])
                .unwrap();
            set_meta(&db, "retry_at", "9999999999999").unwrap();
        }
        a.open()
            .unwrap()
            .execute(
                "INSERT INTO entries(id,source,kind,started,ms,body,has_audio)
            VALUES('secret','typeless','voice_transcript',2,4,'private',0)",
                [],
            )
            .unwrap();
        let mut f = words::load_file(b.dir, "phone", false).unwrap();
        words::save_word(&mut f, "WifiTerm", vec![], WordState::Active, None, "phone").unwrap();
        words::write_atomic(b.dir, &f).unwrap();
        let transfer = || {
            let offer = b.offer(a.manifest().unwrap()).unwrap();
            let (ar, reply) = a.exchange(offer).unwrap();
            (ar, b.finish(reply).unwrap())
        };
        let (ar, br) = transfer();
        assert!(ar.history_changed && br.history_changed && ar.words_changed);
        assert_eq!(a.manifest().unwrap(), b.manifest().unwrap());
        assert_eq!(transfer().0.pulled, 0);
        let mut db = a.open().unwrap();
        history::delete_entry(&mut db, "p-2", "u", "pc", true).unwrap();
        assert!(transfer().1.history_changed);
        let db = b.open().unwrap();
        assert_eq!(
            db.query_row(
                "SELECT count(*) FROM entries WHERE id IN ('secret','p-2')",
                [],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
            0
        );
        assert_eq!(read_state_db(&db).pending, 1);
        assert_eq!(read_state_db(&db).retry_at, 9999999999999);
        drop(db);
        let _ = std::fs::remove_dir_all(root);
    }
}
