//! 跨端共享历史库与统计查询（`history.sqlite3`）。
//! 电脑写 `source = 'valley'`、`id = 'v-{started}'`；手机写 `source = 'phone'`、`id = 'p-{started}'`。

use std::collections::{BTreeMap, HashSet};
use std::path::Path;
use std::time::Duration;

use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

use crate::{bump_ts, now_ms};

pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

pub const PAIRS_VERSION: i64 = 4;

/// 打开并初始化共享 `history.sqlite3`（幂等建表、补列、回填旧桌面行来源）。
pub fn open(path: &Path, owner: &str, device: &str, backfill_valley: bool) -> Result<Connection> {
    if path != Path::new(":memory:") {
        if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            std::fs::create_dir_all(parent)?;
        }
    }
    let db = Connection::open(path)?;
    db.busy_timeout(Duration::from_secs(5))?;
    let version: i64 = db.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    if version < PAIRS_VERSION {
        db.execute_batch("DROP VIEW IF EXISTS pairs;")?;
    }
    db.execute_batch(include_str!("schema.sql"))?;
    if version < PAIRS_VERSION {
        db.execute_batch(&format!("PRAGMA user_version={PAIRS_VERSION};"))?;
    }
    let columns: Vec<String> = db
        .prepare("PRAGMA table_info(entries)")?
        .query_map([], |r| r.get::<_, String>(1))?
        .collect::<rusqlite::Result<_>>()?;
    for (name, ddl) in [
        ("meta_json", "meta_json TEXT NOT NULL DEFAULT ''"),
        ("updated", "updated INTEGER NOT NULL DEFAULT 0"),
        ("owner", "owner TEXT NOT NULL DEFAULT ''"),
        ("device", "device TEXT NOT NULL DEFAULT ''"),
    ] {
        if !columns.iter().any(|c| c == name) {
            db.execute(&format!("ALTER TABLE entries ADD COLUMN {ddl}"), [])?;
            if name == "updated" {
                db.execute("UPDATE entries SET updated=started+ms WHERE updated=0", [])?;
            }
        }
    }
    if backfill_valley && !device.is_empty() {
        db.execute(
            "UPDATE entries SET owner=?1, device=?2 WHERE source='valley' AND device=''",
            [owner, device],
        )?;
    }
    Ok(db)
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct NewEntry {
    /// `'valley'`（电脑）或 `'phone'`（手机）。
    pub source: String,
    pub kind: String,
    pub started: i64,
    pub ms: i64,
    pub raw: String,
    pub draft: String,
    pub body: String,
    pub meta_json: String,
}

impl NewEntry {
    pub fn entry_id(&self) -> String {
        let prefix = if self.source == "phone" { 'p' } else { 'v' };
        format!("{prefix}-{}", self.started)
    }
}

/// 写入一条听写记录，并在同一个 SQLite 事务里登记 `sync_outbox`。
pub fn insert_entry(
    db: &mut Connection,
    item: &NewEntry,
    owner: &str,
    device: &str,
    enqueue_sync: bool,
) -> Result<String> {
    if item.ms <= 0 && item.body.trim().is_empty() {
        return Err("记录为空".into());
    }
    let id = item.entry_id();
    let tx = db.transaction()?;
    let prev: i64 = tx
        .query_row("SELECT updated FROM entries WHERE id=?1", [&id], |r| r.get(0))
        .optional()?
        .unwrap_or(0);
    let updated = bump_ts(prev);
    tx.execute("DELETE FROM tombstones WHERE id=?1", [&id])?;
    tx.execute(
        "INSERT OR REPLACE INTO entries(id,source,kind,started,ms,raw,draft,body,has_audio,meta_json,updated,owner,device)
         VALUES(?1,?2,?3,?4,?5,?6,?7,?8,0,?9,?10,?11,?12)",
        params![
            id,
            item.source,
            item.kind,
            item.started,
            item.ms.max(1),
            item.raw,
            item.draft,
            item.body,
            item.meta_json,
            updated,
            owner,
            device,
        ],
    )?;
    if enqueue_sync && matches!(item.source.as_str(), "valley" | "phone") {
        tx.execute(
            "INSERT OR REPLACE INTO sync_outbox(tbl, id, updated) VALUES('history', ?1, ?2)",
            params![id, updated],
        )?;
    }
    tx.commit()?;
    Ok(id)
}

/// 删除一条记录：
/// - `typeless` 记录进 `omitted`（不同步）；
/// - `valley` / `phone` 记录写 `tombstones` 并在同一事务里登记 `sync_outbox`，两台设备同步删除。
pub fn delete_entry(
    db: &mut Connection,
    id: &str,
    owner: &str,
    device: &str,
    enqueue_sync: bool,
) -> Result<bool> {
    let tx = db.transaction()?;
    let existing: Option<(String, i64)> = tx
        .query_row(
            "SELECT source, updated FROM entries WHERE id=?1",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let Some((source, prev_updated)) = existing else {
        tx.commit()?;
        return Ok(false);
    };
    if source == "typeless" {
        tx.execute("INSERT OR IGNORE INTO omitted(id) VALUES(?1)", [id])?;
    } else if source == "valley" || source == "phone" {
        let prev_tomb: i64 = tx
            .query_row("SELECT updated FROM tombstones WHERE id=?1", [id], |r| r.get(0))
            .optional()?
            .unwrap_or(0);
        let updated = bump_ts(prev_updated.max(prev_tomb));
        tx.execute(
            "INSERT OR REPLACE INTO tombstones(id, updated, owner, device) VALUES(?1, ?2, ?3, ?4)",
            params![id, updated, owner, device],
        )?;
        if enqueue_sync {
            tx.execute(
                "INSERT OR REPLACE INTO sync_outbox(tbl, id, updated) VALUES('history', ?1, ?2)",
                params![id, updated],
            )?;
        }
    }
    tx.execute("DELETE FROM entries WHERE id=?1", [id])?;
    tx.commit()?;
    Ok(true)
}

/// 把手机旧版 SharedPreferences 里最多 50 条「最近」迁进 `history.sqlite3`。幂等（已存在则跳过）。
pub fn migrate_phone_notes(
    db: &mut Connection,
    notes: &[(String, i64)],
    owner: &str,
    device: &str,
    enqueue_sync: bool,
) -> Result<usize> {
    let tx = db.transaction()?;
    let mut moved = 0usize;
    for (text, at) in notes {
        let body = text.trim();
        if body.is_empty() || *at <= 0 {
            continue;
        }
        let id = format!("p-{at}");
        let exists: bool = tx
            .query_row("SELECT 1 FROM entries WHERE id=?1", [&id], |_| Ok(true))
            .optional()?
            .unwrap_or(false);
        let deleted: bool = tx
            .query_row("SELECT 1 FROM tombstones WHERE id=?1", [&id], |_| Ok(true))
            .optional()?
            .unwrap_or(false);
        if exists || deleted {
            continue;
        }
        let updated = (*at).max(1);
        tx.execute(
            "INSERT INTO entries(id,source,kind,started,ms,raw,draft,body,has_audio,meta_json,updated,owner,device)
             VALUES(?1,'phone','deep',?2,1000,'','',?3,0,'',?4,?5,?6)",
            params![id, at, body, updated, owner, device],
        )?;
        if enqueue_sync {
            tx.execute(
                "INSERT OR REPLACE INTO sync_outbox(tbl, id, updated) VALUES('history', ?1, ?2)",
                params![id, updated],
            )?;
        }
        moved += 1;
    }
    tx.commit()?;
    Ok(moved)
}

/// 登记词典表改动进 `sync_outbox`（`tbl` 为 `'word'` / `'context'` / `'suggestion'`）。
pub fn enqueue_outbox(db: &Connection, tbl: &str, id: &str, updated: i64) -> Result<()> {
    db.execute(
        "INSERT INTO sync_outbox(tbl, id, updated) VALUES(?1, ?2, ?3)
         ON CONFLICT(tbl, id) DO UPDATE SET updated = max(excluded.updated, sync_outbox.updated)",
        params![tbl, id, updated],
    )?;
    Ok(())
}

/// 同一事务内批量登记多条词典改动进 `sync_outbox`。
pub fn enqueue_outbox_batch(db: &mut Connection, rows: &[crate::words::DirtyRow]) -> Result<()> {
    if rows.is_empty() {
        return Ok(());
    }
    let tx = db.transaction()?;
    {
        let mut stmt = tx.prepare(
            "INSERT INTO sync_outbox(tbl, id, updated) VALUES(?1, ?2, ?3)
             ON CONFLICT(tbl, id) DO UPDATE SET updated = max(excluded.updated, sync_outbox.updated)",
        )?;
        for r in rows {
            stmt.execute(params![r.tbl, r.id, r.updated])?;
        }
    }
    tx.commit()?;
    Ok(())
}

// ------------------------------------------------------------------ 共享历史列表查询（供手机端复用）

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HistoryItem {
    pub id: String,
    pub source: String,
    pub kind: String,
    pub started: i64,
    pub ms: i64,
    pub body: String,
    pub raw: String,
    pub draft: String,
    pub meta_json: String,
    pub updated: i64,
    pub device: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HistoryPage {
    pub items: Vec<HistoryItem>,
    pub total: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct HistoryDateBucket {
    pub day: String,
    pub count: i64,
}

/// 手机端和轻量查询共用：`scope` 为 `"all"`（电脑+手机）、`"valley"`（电脑）、`"phone"`（手机）。
pub fn list_valley_entries(
    db: &Connection,
    scope: &str,
    query: &str,
    offset: usize,
    limit: usize,
) -> Result<HistoryPage> {
    list_valley_entries_filtered(db, scope, query, None, None, offset, limit)
}

/// 支持本地自然日半开区间 `[start_ms, end_ms)` 过滤的分页历史查询（同时在原文、词典稿、成品上检索）。
pub fn list_valley_entries_filtered(
    db: &Connection,
    scope: &str,
    query: &str,
    start_ms: Option<i64>,
    end_ms: Option<i64>,
    offset: usize,
    limit: usize,
) -> Result<HistoryPage> {
    let limit = limit.clamp(1, 100) as i64;
    let source_clause = match scope {
        "valley" | "desktop" => "source='valley'",
        "phone" => "source='phone'",
        _ => "source IN ('valley','phone')",
    };
    let where_sql = format!(
        "WHERE {source_clause}
           AND (?1='' OR instr(lower(body),lower(?1)) OR instr(lower(raw),lower(?1)) OR instr(lower(draft),lower(?1)))
           AND (?2 IS NULL OR started >= ?2)
           AND (?3 IS NULL OR started < ?3)"
    );
    let q = query.trim();
    let total: i64 = db.query_row(
        &format!("SELECT count(*) FROM entries {where_sql}"),
        params![q, start_ms, end_ms],
        |r| r.get(0),
    )?;
    let mut stmt = db.prepare(&format!(
        "SELECT id,source,kind,started,ms,body,raw,draft,meta_json,updated,device
         FROM entries {where_sql}
         ORDER BY started DESC, id DESC LIMIT ?4 OFFSET ?5"
    ))?;
    let items = stmt
        .query_map(params![q, start_ms, end_ms, limit, offset as i64], |r| {
            Ok(HistoryItem {
                id: r.get(0)?,
                source: r.get(1)?,
                kind: r.get(2)?,
                started: r.get(3)?,
                ms: r.get(4)?,
                body: r.get(5)?,
                raw: r.get(6)?,
                draft: r.get(7)?,
                meta_json: r.get(8)?,
                updated: r.get(9)?,
                device: r.get(10)?,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(HistoryPage { items, total })
}

/// 列出当前来源与搜索条件下所有有记录的本地自然日及条数（跨越 30 天与跨年，倒序返回），供日期直达日历使用。
pub fn list_valley_dates(db: &Connection, scope: &str, query: &str) -> Result<Vec<HistoryDateBucket>> {
    let source_clause = match scope {
        "valley" | "desktop" => "source='valley'",
        "phone" => "source='phone'",
        _ => "source IN ('valley','phone')",
    };
    let q = query.trim();
    let mut stmt = db.prepare(&format!(
        "SELECT date(started/1000,'unixepoch','localtime') AS d, count(*)
         FROM entries
         WHERE {source_clause}
           AND (?1='' OR instr(lower(body),lower(?1)) OR instr(lower(raw),lower(?1)) OR instr(lower(draft),lower(?1)))
         GROUP BY d
         ORDER BY d DESC"
    ))?;
    let rows = stmt
        .query_map([q], |r| {
            Ok(HistoryDateBucket {
                day: r.get(0)?,
                count: r.get(1)?,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}

// ------------------------------------------------------------------ 洞察统计（桌面与手机共用）

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct DayStat {
    pub day: String,
    pub source: String,
    pub count: i64,
    pub chars: i64,
    pub ms: i64,
    pub api_calls: i64,
    pub prompt: i64,
    pub hit: i64,
    pub completion: i64,
    pub cost: f64,
}

/// 按本地自然日与来源汇总统计。`valley` 与 `phone` 都会提取 `deep_usage`。
pub fn insights(db: &Connection) -> Result<Vec<DayStat>> {
    let mut stmt = db.prepare(
        "WITH x AS (
           SELECT source, date(started/1000,'unixepoch','localtime') AS d, length(body) AS n, ms,
                  json_extract(CASE WHEN source IN ('valley','phone') AND json_valid(meta_json) THEN meta_json END,
                               '$.deep_usage') AS u
           FROM entries WHERE body<>'')
         SELECT d, source, count(*), sum(n), sum(ms), count(u),
                sum(coalesce(json_extract(u,'$.prompt'),0)), sum(coalesce(json_extract(u,'$.hit'),0)),
                sum(coalesce(json_extract(u,'$.completion'),0)), sum(coalesce(json_extract(u,'$.cost_yuan'),0.0))
         FROM x GROUP BY d, source ORDER BY d",
    )?;
    let days = stmt
        .query_map([], |r| {
            Ok(DayStat {
                day: r.get(0)?,
                source: r.get(1)?,
                count: r.get(2)?,
                chars: r.get(3)?,
                ms: r.get(4)?,
                api_calls: r.get(5)?,
                prompt: r.get(6)?,
                hit: r.get(7)?,
                completion: r.get(8)?,
                cost: r.get(9)?,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(days)
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct InsightsDay {
    pub day: String,
    pub count: i64,
    pub chars: i64,
    pub ms: i64,
    pub api_calls: i64,
    pub prompt: i64,
    pub hit: i64,
    pub completion: i64,
    pub cost: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct InsightsSummary {
    pub scope: String,
    pub total_chars: i64,
    pub total_ms: i64,
    pub total_count: i64,
    pub wpm: i64,
    pub today_chars: i64,
    pub today_ms: i64,
    pub today_count: i64,
    pub streak_current: i64,
    pub streak_best: i64,
    pub active_days_year: i64,
    pub total_cost: f64,
    pub cost_30d: f64,
    pub total_api_calls: i64,
    pub total_hit: i64,
    pub total_prompt: i64,
    pub total_completion: i64,
    /// 按天聚合（仅包含 scope 匹配来源），升序排列，供手机直接画热力图、近 30 天字数与花费图。
    pub days: Vec<InsightsDay>,
    pub today: String,
}

fn day_to_ordinal(day: &str) -> Option<i64> {
    let mut it = day.split('-');
    let y: i64 = it.next()?.parse().ok()?;
    let m: i64 = it.next()?.parse().ok()?;
    let d: i64 = it.next()?.parse().ok()?;
    let y_adj = if m <= 2 { y - 1 } else { y };
    let era = y_adj.div_euclid(400);
    let yoe = y_adj - era * 400;
    let mp = if m > 2 { m - 3 } else { m + 9 };
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    Some(era * 146_097 + doe - 719_468)
}

fn today_local(db: &Connection) -> String {
    db.query_row(
        "SELECT date(?1/1000,'unixepoch','localtime')",
        [now_ms()],
        |r| r.get::<_, String>(0),
    )
    .unwrap_or_default()
}

/// 手机洞察页一次算好所有数字与按日数组，Kotlin 只管画。
/// `scope`：`"all"`（电脑+手机）、`"valley"`（电脑）、`"phone"`（手机）。
pub fn insights_summary(db: &Connection, scope: &str) -> Result<InsightsSummary> {
    let raw = insights(db)?;
    let today = today_local(db);
    let today_ord = day_to_ordinal(&today).unwrap_or(0);
    let mut merged: BTreeMap<String, InsightsDay> = BTreeMap::new();
    for s in raw {
        let keep = match scope {
            "valley" | "desktop" => s.source == "valley",
            "phone" => s.source == "phone",
            _ => s.source == "valley" || s.source == "phone",
        };
        if !keep {
            continue;
        }
        let e = merged.entry(s.day.clone()).or_insert_with(|| InsightsDay {
            day: s.day.clone(),
            ..Default::default()
        });
        e.count += s.count;
        e.chars += s.chars;
        e.ms += s.ms;
        e.api_calls += s.api_calls;
        e.prompt += s.prompt;
        e.hit += s.hit;
        e.completion += s.completion;
        e.cost += s.cost;
    }

    let mut out = InsightsSummary {
        scope: scope.to_string(),
        today: today.clone(),
        ..Default::default()
    };
    let mut active_ords: HashSet<i64> = HashSet::new();
    for d in merged.values() {
        out.total_chars += d.chars;
        out.total_ms += d.ms;
        out.total_count += d.count;
        out.total_cost += d.cost;
        out.total_api_calls += d.api_calls;
        out.total_hit += d.hit;
        out.total_prompt += d.prompt;
        out.total_completion += d.completion;
        if d.day == today {
            out.today_chars = d.chars;
            out.today_ms = d.ms;
            out.today_count = d.count;
        }
        if let Some(ord) = day_to_ordinal(&d.day) {
            if d.count > 0 {
                active_ords.insert(ord);
                if today_ord - ord >= 0 && today_ord - ord < 365 {
                    out.active_days_year += 1;
                }
            }
            if today_ord - ord >= 0 && today_ord - ord < 30 {
                out.cost_30d += d.cost;
            }
        }
    }
    if out.total_ms > 0 {
        out.wpm = ((out.total_chars as f64) / (out.total_ms as f64 / 60_000.0)).round() as i64;
    }
    // 当前连续天数（今天或昨天有记录起算）
    let mut cur_ord = if active_ords.contains(&today_ord) {
        today_ord
    } else {
        today_ord - 1
    };
    while active_ords.contains(&cur_ord) {
        out.streak_current += 1;
        cur_ord -= 1;
    }
    let mut sorted_ords: Vec<i64> = active_ords.into_iter().collect();
    sorted_ords.sort_unstable();
    let (mut best, mut run, mut prev) = (0i64, 0i64, None);
    for ord in sorted_ords {
        run = if prev == Some(ord - 1) { run + 1 } else { 1 };
        if run > best {
            best = run;
        }
        prev = Some(ord);
    }
    out.streak_best = best;
    out.days = merged.into_values().collect();
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn phone_entries_do_not_pair_with_typeless_and_include_in_valley_insights() {
        let dir = std::env::temp_dir().join(format!("valley-store-h-{}", crate::new_id()));
        let mut db = open(&dir.join("history.sqlite3"), "owner1", "dev-phone", false).unwrap();
        let ts = 1_798_100_000_000i64;
        // 插入一条手机记录和一条同时间 Typeless 记录
        let pid = insert_entry(
            &mut db,
            &NewEntry {
                source: "phone".into(),
                kind: "deep".into(),
                started: ts,
                ms: 4000,
                raw: "测试手机".into(),
                draft: "测试手机".into(),
                body: "测试手机。".into(),
                meta_json: r#"{"deep_usage":{"prompt":500,"hit":300,"completion":20,"cost_yuan":0.001}}"#.into(),
            },
            "owner1",
            "dev-phone",
            true,
        )
        .unwrap();
        assert_eq!(pid, format!("p-{ts}"));
        db.execute(
            "INSERT INTO entries(id,source,kind,started,ms,body,has_audio) VALUES('t-1','typeless','voice_transcript',?1,4000,'测试手机。',0)",
            [ts],
        )
        .unwrap();
        let pairs: i64 = db.query_row("SELECT count(*) FROM pairs", [], |r| r.get(0)).unwrap();
        assert_eq!(pairs, 0, "phone entries must never pair with Typeless");

        let sum_all = insights_summary(&db, "all").unwrap();
        assert_eq!(sum_all.total_count, 1);
        assert_eq!(sum_all.total_api_calls, 1);
        assert!((sum_all.total_cost - 0.001).abs() < 1e-9);
        assert_eq!(insights_summary(&db, "valley").unwrap().total_count, 0);
        assert_eq!(insights_summary(&db, "phone").unwrap().total_count, 1);

        // 队列已登记，删除后写墓碑且再次登记队列
        let outbox: i64 = db.query_row("SELECT count(*) FROM sync_outbox WHERE tbl='history' AND id=?1", [&pid], |r| r.get(0)).unwrap();
        assert_eq!(outbox, 1);
        assert!(delete_entry(&mut db, &pid, "owner1", "dev-phone", true).unwrap());
        let tomb: i64 = db.query_row("SELECT count(*) FROM tombstones WHERE id=?1", [&pid], |r| r.get(0)).unwrap();
        assert_eq!(tomb, 1);
        assert_eq!(list_valley_entries(&db, "all", "", 0, 20).unwrap().total, 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn phone_notes_migration_is_idempotent() {
        let dir = std::env::temp_dir().join(format!("valley-store-m-{}", crate::new_id()));
        let mut db = open(&dir.join("history.sqlite3"), "o", "d", false).unwrap();
        let notes = vec![("第一句".to_string(), 1_798_000_000_000i64), ("第二句".to_string(), 1_798_000_010_000i64)];
        assert_eq!(migrate_phone_notes(&mut db, &notes, "o", "d", true).unwrap(), 2);
        assert_eq!(migrate_phone_notes(&mut db, &notes, "o", "d", true).unwrap(), 0);
        let page = list_valley_entries(&db, "phone", "", 0, 20).unwrap();
        assert_eq!(page.total, 2);
        assert_eq!(page.items[0].id, "p-1798000010000");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn filtered_history_uses_half_open_bounds_and_lists_dates_across_years() {
        let dir = std::env::temp_dir().join(format!("valley-store-dates-{}", crate::new_id()));
        let mut db = open(&dir.join("history.sqlite3"), "o", "d", false).unwrap();
        let d_old = 1_767_139_200_000i64; // 2025-12-31
        let d_mid = 1_796_083_200_000i64; // 2026-12-01
        let d_new = 1_798_070_400_000i64; // 2026-12-24
        for (src, ts, raw, body) in [
            ("valley", d_old, "去年相机旧记录", "去年相机旧记录。"),
            ("phone", d_mid, "月初原话测试", "月初整理成品。"),
            ("phone", d_new, "今天相机记录", "今天相机记录。"),
        ] {
            insert_entry(
                &mut db,
                &NewEntry {
                    source: src.into(),
                    kind: "deep".into(),
                    started: ts,
                    ms: 2000,
                    raw: raw.into(),
                    draft: raw.into(),
                    body: body.into(),
                    meta_json: "{}".into(),
                },
                "o",
                "d",
                false,
            )
            .unwrap();
        }
        // 半开区间 [d_mid, d_new)：命中 d_mid，排除边界 d_new
        let half = list_valley_entries_filtered(&db, "all", "", Some(d_mid), Some(d_new), 0, 20).unwrap();
        assert_eq!(half.total, 1);
        assert_eq!(half.items[0].started, d_mid);

        // 搜「相机」应列出跨年的两条日期
        let dates = list_valley_dates(&db, "all", "相机").unwrap();
        assert_eq!(dates.len(), 2);
        assert_eq!(dates[0].count, 1);
        assert_eq!(dates[1].count, 1);
        // 按来源筛选手机只剩 1 条「相机」日期
        let phone_dates = list_valley_dates(&db, "phone", "相机").unwrap();
        assert_eq!(phone_dates.len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
