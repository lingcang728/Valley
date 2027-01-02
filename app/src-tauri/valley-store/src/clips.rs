//! 剪贴板历史（`clips.sqlite3` + `clips/` 里的图片文件），两端共用，和听写历史分开存。
//! - 编号就是内容的哈希：同一样东西再复制一次只是挪到最前，两端各复制一次也只有一条；
//! - 删除留下不含内容的记号，下次直连时另一端跟着删；
//! - 两端按同一条规则清理，所以清掉的不会又被对方送回来。

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::{bump_ts, now_ms};

/// 没固定的最多留这么多条、这么久。
pub const KEEP: usize = 200;
const KEEP_MS: i64 = 30 * 24 * 3600 * 1000;
/// 没固定的图片加起来最多占这么多。
const IMAGE_TOTAL: i64 = 200 * 1024 * 1024;
pub const MAX_TEXT: usize = 200_000;
pub const MAX_IMAGE: usize = 16 * 1024 * 1024;
/// 一次直连最多带这么多图片，剩下的下一次接着带。
const BATCH_IMAGE: i64 = 40 * 1024 * 1024;
/// 「已删除」的记号留这么久，够对方连上来一次。
const TOMB_MS: i64 = 60 * 24 * 3600 * 1000;

type Result<T> = std::result::Result<T, String>;
fn err(e: impl std::fmt::Display) -> String {
    format!("剪贴板历史：{e}")
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Clip {
    pub id: String,
    /// "text" 或 "image"。
    pub kind: String,
    #[serde(default)]
    pub body: String,
    #[serde(default)]
    pub mime: String,
    #[serde(default)]
    pub w: u32,
    #[serde(default)]
    pub h: u32,
    /// 图片文件多大。
    #[serde(default)]
    pub bytes: i64,
    /// 最近一次复制的时刻。
    pub at: i64,
    /// 在哪台设备上复制的。
    #[serde(default)]
    pub device: String,
    #[serde(default)]
    pub pinned: bool,
    #[serde(default)]
    pub gone: bool,
    pub updated: i64,
}

impl Clip {
    fn image(&self) -> bool {
        self.kind == "image" && !self.gone
    }
}

/// 手机先看电脑有什么，再决定送什么、要什么。
#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Manifest {
    pub rows: HashMap<String, i64>,
}

/// 一趟里送的条目和想要的编号；图片的字节按 `rows` 的顺序跟在后面。
#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Delta {
    pub rows: Vec<Clip>,
    #[serde(default)]
    pub want: Vec<String>,
}

pub struct Clips {
    db: Connection,
    dir: PathBuf,
    device: String,
}

const COLS: &str = "id,kind,body,mime,w,h,bytes,at,device,pinned,gone,updated";
fn row(r: &rusqlite::Row) -> rusqlite::Result<Clip> {
    Ok(Clip {
        id: r.get(0)?,
        kind: r.get(1)?,
        body: r.get(2)?,
        mime: r.get(3)?,
        w: r.get(4)?,
        h: r.get(5)?,
        bytes: r.get(6)?,
        at: r.get(7)?,
        device: r.get(8)?,
        pinned: r.get(9)?,
        gone: r.get(10)?,
        updated: r.get(11)?,
    })
}

pub fn id_of(kind: &str, data: &[u8]) -> String {
    let mut h = Sha256::new();
    h.update(kind.as_bytes());
    h.update([0]);
    h.update(data);
    h.finalize()[..16].iter().map(|b| format!("{b:02x}")).collect()
}

/// 对方送来的编号会拼进文件名，只认自己算得出来的那种样子。
fn safe(id: &str) -> bool {
    id.len() == 32 && id.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

impl Clips {
    pub fn open(data_dir: &Path, device: &str) -> Result<Self> {
        let dir = data_dir.join("clips");
        std::fs::create_dir_all(&dir).map_err(err)?;
        let db = Connection::open(data_dir.join("clips.sqlite3")).map_err(err)?;
        db.busy_timeout(Duration::from_secs(5)).map_err(err)?;
        db.execute_batch(
            "PRAGMA secure_delete=ON;
             CREATE TABLE IF NOT EXISTS clips(
               id TEXT PRIMARY KEY, kind TEXT NOT NULL, body TEXT NOT NULL DEFAULT '', mime TEXT NOT NULL DEFAULT '',
               w INTEGER NOT NULL DEFAULT 0, h INTEGER NOT NULL DEFAULT 0, bytes INTEGER NOT NULL DEFAULT 0,
               at INTEGER NOT NULL, device TEXT NOT NULL DEFAULT '', pinned INTEGER NOT NULL DEFAULT 0,
               gone INTEGER NOT NULL DEFAULT 0, updated INTEGER NOT NULL);
             CREATE INDEX IF NOT EXISTS clips_at ON clips(gone, at DESC);",
        )
        .map_err(err)?;
        Ok(Self { db, dir, device: device.into() })
    }

    pub fn file(&self, id: &str) -> PathBuf {
        self.dir.join(id)
    }

    pub fn get(&self, id: &str) -> Result<Option<Clip>> {
        self.db
            .query_row(&format!("SELECT {COLS} FROM clips WHERE id=?1"), [id], row)
            .optional()
            .map_err(err)
    }

    fn put(&self, c: &Clip) -> Result<()> {
        self.db
            .execute(
                &format!("INSERT OR REPLACE INTO clips({COLS}) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12)"),
                params![c.id, c.kind, c.body, c.mime, c.w, c.h, c.bytes, c.at, c.device, c.pinned, c.gone, c.updated],
            )
            .map(|_| ())
            .map_err(err)
    }

    /// 记下刚复制的文字。空白、太长的不记。
    pub fn add_text(&self, text: &str) -> Result<Option<Clip>> {
        if text.trim().is_empty() || text.len() > MAX_TEXT {
            return Ok(None);
        }
        self.add(Clip {
            id: id_of("text", text.as_bytes()),
            kind: "text".into(),
            body: text.into(),
            ..blank()
        })
    }

    /// 记下刚复制的图片，[data] 是 PNG 或 JPEG。
    pub fn add_image(&self, data: &[u8], mime: &str, w: u32, h: u32) -> Result<Option<Clip>> {
        if data.is_empty() || data.len() > MAX_IMAGE {
            return Ok(None);
        }
        let id = id_of("image", data);
        let part = self.dir.join(format!("{id}.part"));
        std::fs::write(&part, data).and_then(|_| std::fs::rename(&part, self.file(&id))).map_err(err)?;
        self.add(Clip { id, kind: "image".into(), mime: mime.into(), w, h, bytes: data.len() as i64, ..blank() })
    }

    fn add(&self, mut c: Clip) -> Result<Option<Clip>> {
        let old = self.get(&c.id)?;
        c.updated = bump_ts(old.as_ref().map_or(0, |o| o.updated));
        c.at = now_ms();
        c.device = self.device.clone();
        c.pinned = old.is_some_and(|o| o.pinned && !o.gone);
        self.put(&c)?;
        self.prune()?;
        Ok(Some(c))
    }

    pub fn list(&self, query: &str, offset: usize, limit: usize) -> Result<Vec<Clip>> {
        let like = format!("%{}%", query.trim().replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_"));
        let mut q = self
            .db
            .prepare(&format!(
                "SELECT {COLS} FROM clips WHERE gone=0 AND (?1='%%' OR body LIKE ?1 ESCAPE '\\')
                 ORDER BY pinned DESC, at DESC LIMIT ?2 OFFSET ?3"
            ))
            .map_err(err)?;
        let out = q.query_map(params![like, limit as i64, offset as i64], row).map_err(err)?.collect::<rusqlite::Result<_>>().map_err(err);
        out
    }

    pub fn latest(&self) -> Result<Option<Clip>> {
        self.db
            .query_row(&format!("SELECT {COLS} FROM clips WHERE gone=0 ORDER BY at DESC LIMIT 1"), [], row)
            .optional()
            .map_err(err)
    }

    pub fn pin(&self, id: &str, on: bool) -> Result<()> {
        if let Some(mut c) = self.get(id)?.filter(|c| !c.gone) {
            c.pinned = on;
            c.updated = bump_ts(c.updated);
            self.put(&c)?;
        }
        Ok(())
    }

    pub fn delete(&self, id: &str) -> Result<()> {
        if let Some(c) = self.get(id)? {
            self.bury(&c)?;
        }
        Ok(())
    }

    /// 清空，固定的留着。返回清了几条。
    pub fn clear(&self) -> Result<usize> {
        let all = self.rows("gone=0 AND pinned=0")?;
        for c in &all {
            self.bury(c)?;
        }
        Ok(all.len())
    }

    fn bury(&self, c: &Clip) -> Result<()> {
        self.put(&Clip { id: c.id.clone(), kind: c.kind.clone(), at: c.at, gone: true, updated: bump_ts(c.updated), ..blank() })?;
        let _ = std::fs::remove_file(self.file(&c.id));
        Ok(())
    }

    fn rows(&self, cond: &str) -> Result<Vec<Clip>> {
        let mut q = self.db.prepare(&format!("SELECT {COLS} FROM clips WHERE {cond} ORDER BY at DESC, id")).map_err(err)?;
        let out = q.query_map([], row).map_err(err)?.collect::<rusqlite::Result<_>>().map_err(err);
        out
    }

    fn prune(&self) -> Result<()> {
        let now = now_ms();
        let mut images = 0;
        for (i, c) in self.rows("gone=0 AND pinned=0")?.iter().enumerate() {
            images += c.bytes;
            if i >= KEEP || now - c.at > KEEP_MS || (c.image() && images > IMAGE_TOTAL) {
                self.db.execute("DELETE FROM clips WHERE id=?1", [&c.id]).map_err(err)?;
                let _ = std::fs::remove_file(self.file(&c.id));
            }
        }
        self.db.execute("DELETE FROM clips WHERE gone=1 AND updated<?1", [now - TOMB_MS]).map_err(err)?;
        Ok(())
    }

    // ------------------------------------------------------------------ 直连

    pub fn manifest(&self) -> Result<Manifest> {
        Ok(Manifest { rows: self.rows("1")?.into_iter().map(|c| (c.id, c.updated)).collect() })
    }

    /// 手机：对照电脑的清单，算出该送的和想要的。
    pub fn offer(&self, theirs: &Manifest) -> Result<Delta> {
        let mine = self.rows("1")?;
        let known: HashMap<&str, i64> = mine.iter().map(|c| (c.id.as_str(), c.updated)).collect();
        let want = theirs
            .rows
            .iter()
            .filter(|(id, at)| safe(id) && known.get(id.as_str()).is_none_or(|m| m < *at))
            .map(|(id, _)| id.clone())
            .collect();
        let rows = mine.iter().filter(|c| theirs.rows.get(&c.id).is_none_or(|t| *t < c.updated)).cloned().collect();
        Ok(Delta { rows: self.ready(rows), want })
    }

    /// 电脑：把手机想要的挑出来。
    pub fn answer(&self, want: &[String]) -> Result<Delta> {
        let mut rows = Vec::new();
        for id in want.iter().filter(|id| safe(id)) {
            rows.extend(self.get(id)?);
        }
        rows.sort_by_key(|c| std::cmp::Reverse(c.at));
        Ok(Delta { rows: self.ready(rows), want: Vec::new() })
    }

    /// 图片文件还在、没超这一趟的量才送。
    fn ready(&self, rows: Vec<Clip>) -> Vec<Clip> {
        let mut total = 0;
        rows.into_iter()
            .filter(|c| {
                if !c.image() {
                    return true;
                }
                if std::fs::metadata(self.file(&c.id)).map(|m| m.len() as i64).ok() != Some(c.bytes) {
                    return false;
                }
                total += c.bytes;
                total <= BATCH_IMAGE
            })
            .collect()
    }

    /// 对方说的尺寸和编号合不合规矩；不合的整趟都不收。
    pub fn check(d: &Delta) -> Result<()> {
        let total: i64 = d.rows.iter().filter(|c| c.image()).map(|c| c.bytes.max(0)).sum();
        let ok = d.rows.iter().all(|c| {
            safe(&c.id) && matches!(c.kind.as_str(), "text" | "image") && c.body.len() <= MAX_TEXT && (!c.image() || (1..=MAX_IMAGE as i64).contains(&c.bytes))
        });
        if ok && total <= BATCH_IMAGE { Ok(()) } else { Err(err("对方送来的内容不对")) }
    }

    /// 收下对方的条目，新的赢。图片字节要先放在 `clips/<编号>.part`。返回真正变了的。
    pub fn merge(&self, d: Delta) -> Result<Vec<Clip>> {
        Self::check(&d)?;
        let soon = now_ms() + 5 * 60_000;
        let mut changed = Vec::new();
        for mut c in d.rows {
            let part = self.dir.join(format!("{}.part", c.id));
            let newer = self.get(&c.id)?.is_none_or(|o| o.updated < c.updated);
            let sound = if c.gone {
                true
            } else if c.kind == "text" {
                id_of("text", c.body.as_bytes()) == c.id
            } else {
                std::fs::read(&part).is_ok_and(|b| id_of("image", &b) == c.id)
            };
            if !newer || !sound {
                let _ = std::fs::remove_file(&part);
                continue;
            }
            // 对方的钟快了很多，也别让它一直霸着最前面。
            c.at = c.at.min(soon);
            if c.gone {
                c = Clip { id: c.id, kind: c.kind, at: c.at, gone: true, updated: c.updated, ..blank() };
                let _ = std::fs::remove_file(self.file(&c.id));
            } else if c.kind == "image" {
                std::fs::rename(&part, self.file(&c.id)).map_err(err)?;
            }
            self.put(&c)?;
            changed.push(c);
        }
        self.prune()?;
        Ok(changed)
    }
}

fn blank() -> Clip {
    Clip {
        id: String::new(),
        kind: String::new(),
        body: String::new(),
        mime: String::new(),
        w: 0,
        h: 0,
        bytes: 0,
        at: 0,
        device: String::new(),
        pinned: false,
        gone: false,
        updated: 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("valley-clips-{name}-{}", crate::new_id()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// 走一遍真实的一趟：电脑给清单 → 手机送和要 → 电脑收下再回。
    fn exchange(phone: &Clips, pc: &Clips) {
        let up = phone.offer(&pc.manifest().unwrap()).unwrap();
        carry(phone, pc, &up);
        let want = up.want.clone();
        pc.merge(up).unwrap();
        let down = pc.answer(&want).unwrap();
        carry(pc, phone, &down);
        phone.merge(down).unwrap();
    }
    fn carry(from: &Clips, to: &Clips, d: &Delta) {
        for c in d.rows.iter().filter(|c| c.image()) {
            std::fs::copy(from.file(&c.id), to.dir.join(format!("{}.part", c.id))).unwrap();
        }
    }
    fn ids(c: &Clips) -> Vec<String> {
        c.list("", 0, 1000).unwrap().into_iter().map(|c| c.id).collect()
    }

    #[test]
    fn both_sides_end_up_with_the_same_list_and_deletes_travel() {
        let (a, b) = (tmp("a"), tmp("b"));
        let (phone, pc) = (Clips::open(&a, "phone").unwrap(), Clips::open(&b, "pc").unwrap());
        phone.add_text("手机上的").unwrap();
        pc.add_text("电脑上的 100%").unwrap();
        let img = phone.add_image(b"\x89PNG....", "image/png", 2, 2).unwrap().unwrap();
        exchange(&phone, &pc);
        assert_eq!(ids(&phone), ids(&pc));
        assert_eq!(ids(&pc).len(), 3);
        assert_eq!(std::fs::read(pc.file(&img.id)).unwrap(), b"\x89PNG....");
        assert_eq!(pc.list("100%", 0, 9).unwrap().len(), 1);

        pc.delete(&img.id).unwrap();
        exchange(&phone, &pc);
        assert_eq!(ids(&phone).len(), 2);
        assert!(!phone.file(&img.id).exists());
        // 删过的再复制一次，就是又要它了。
        phone.add_image(b"\x89PNG....", "image/png", 2, 2).unwrap();
        exchange(&phone, &pc);
        assert_eq!(ids(&pc).len(), 3);
        // 什么都没变时，一趟不再搬东西。
        let idle = phone.offer(&pc.manifest().unwrap()).unwrap();
        assert!(idle.rows.is_empty() && idle.want.is_empty());
        let _ = (std::fs::remove_dir_all(a), std::fs::remove_dir_all(b));
    }

    #[test]
    fn old_ones_leave_but_pinned_stay_and_never_come_back() {
        let (a, b) = (tmp("c"), tmp("d"));
        let (phone, pc) = (Clips::open(&a, "phone").unwrap(), Clips::open(&b, "pc").unwrap());
        let keep = phone.add_text("固定的").unwrap().unwrap();
        phone.pin(&keep.id, true).unwrap();
        phone.add_text("最旧的").unwrap();
        exchange(&phone, &pc);
        for i in 0..KEEP {
            std::thread::sleep(Duration::from_millis(1));
            pc.add_text(&format!("第 {i} 条")).unwrap();
        }
        exchange(&phone, &pc);
        exchange(&phone, &pc);
        for side in [&phone, &pc] {
            assert_eq!(side.list("", 0, 1000).unwrap().len(), KEEP + 1);
            assert!(side.list("最旧", 0, 9).unwrap().is_empty());
            assert!(side.get(&keep.id).unwrap().unwrap().pinned);
        }
        let _ = (std::fs::remove_dir_all(a), std::fs::remove_dir_all(b));
    }

    #[test]
    fn forged_rows_are_refused() {
        let a = tmp("e");
        let pc = Clips::open(&a, "pc").unwrap();
        let bad = |id: &str| Delta { rows: vec![Clip { id: id.into(), kind: "text".into(), body: "x".into(), at: 1, updated: 1, ..blank() }], want: vec![] };
        assert!(pc.merge(bad("../../config.json")).is_err());
        // 编号和内容对不上的悄悄丢掉。
        assert!(pc.merge(bad(&"a".repeat(32))).unwrap().is_empty());
        assert!(pc.answer(&["../config.json".into()]).unwrap().rows.is_empty());
        let _ = std::fs::remove_dir_all(a);
    }
}
