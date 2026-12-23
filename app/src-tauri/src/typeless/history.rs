//! Only read completed rows from the installed client's two history schemas.
//! Never follow paths from SQLite, copy audio BLOBs into Valley's DB, inspect UI context, or use cloud credentials.
use crate::history::Result;
use rusqlite::{params, Connection, OpenFlags, OptionalExtension};
use std::{
    fs,
    path::{Path, PathBuf},
    time::SystemTime,
};

pub(crate) fn root() -> Result<PathBuf> {
    Ok(PathBuf::from(std::env::var_os("APPDATA").ok_or("找不到用户目录")?).join("Typeless.exe"))
}

pub(crate) fn stamp() -> [Option<SystemTime>; 3] {
    ["typeless.db", "typeless.db-wal", "Recordings"]
        .map(|name| fs::metadata(root().ok()?.join(name)).ok()?.modified().ok())
}

pub(crate) fn is_uuid(id: &str) -> bool {
    id.len() == 36
        && id.bytes().enumerate().all(|(i, x)| {
            if matches!(i, 8 | 13 | 18 | 23) {
                x == b'-'
            } else {
                x.is_ascii_hexdigit()
            }
        })
}

struct Row {
    id: String,
    kind: String,
    body: String,
    ms: i64,
    started: i64,
    local: bool,
    meta_json: String,
}

fn table_has_column(tx: &Connection, table: &str, col: &str) -> bool {
    tx.prepare(&format!("PRAGMA table_info({table})"))
        .and_then(|mut s| {
            let names = s
                .query_map([], |r| r.get::<_, String>(1))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(names.iter().any(|n| n.eq_ignore_ascii_case(col)))
        })
        .unwrap_or(false)
}

fn build_typeless_meta(started: i64, ms: i64, updated_ms: Option<i64>, app_version: &str) -> String {
    // 仅当 updated_at 落在录音结束后 0..=120 秒内才视为本次转录处理耗时，过滤事后云端回写改时间戳的异常行。
    let proc_ms = updated_ms
        .map(|u| u - (started + ms))
        .filter(|&d| (0..=120_000).contains(&d));
    let ver = app_version.trim();
    if proc_ms.is_none() && ver.is_empty() {
        return String::new();
    }
    let mut obj = serde_json::Map::new();
    if let Some(p) = proc_ms {
        obj.insert("proc_ms".into(), serde_json::json!(p));
    }
    if !ver.is_empty() {
        obj.insert("app_version".into(), serde_json::json!(ver));
    }
    serde_json::Value::Object(obj).to_string()
}

fn rows(path: &Path, full: bool) -> Result<(String, Vec<Row>)> {
    let src = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .map_err(|_| "无法只读打开本机 Typeless 历史库")?;
    src.execute_batch("PRAGMA query_only=ON; PRAGMA trusted_schema=OFF;")?;
    let tx = src.unchecked_transaction()?;
    let mut out = Vec::new();
    let mut account = None;
    for (table, status) in [("history_v2", "completed"), ("history", "transcript")] {
        if table == "history" && (!full || !tx.table_exists(None, "history")?) {
            continue;
        }
        let has_updated = table_has_column(&tx, table, "updated_at");
        let has_ver = table_has_column(&tx, table, "app_version");
        let updated_expr = if has_updated {
            "cast(round(unixepoch(updated_at,'subsec')*1000) as integer)"
        } else {
            "NULL"
        };
        let ver_expr = if has_ver { "coalesce(app_version,'')" } else { "''" };
        let recent = if full {
            String::new()
        } else {
            format!("AND rowid>(SELECT max(rowid)-128 FROM {table})")
        };
        let mut stmt = tx.prepare(&format!(
            "SELECT id,user_id,mode,coalesce(refined_text,''),
            cast(round(duration*1000) as integer),cast(round(unixepoch(created_at,'subsec')*1000) as integer),
            coalesce(audio_local_path,'')<>'',{updated_expr},{ver_expr} FROM {table}
            WHERE status=?1 AND mode IN ('voice_transcript','voice_translation','voice_command')
            AND user_id IS NOT NULL AND duration>0 {recent} ORDER BY rowid DESC"
        ))?;
        let mut cursor = stmt.query([status])?;
        while let Some(row) = cursor.next()? {
            let owner: String = row.get(1)?;
            if owner.is_empty() {
                continue;
            }
            if account.get_or_insert_with(|| owner.clone()) != &owner {
                return Err("本机存在多个 Typeless 账户，已停止导入以免混用".into());
            }
            let id: String = row.get(0)?;
            if !is_uuid(&id) {
                continue;
            }
            let body: String = row.get(3)?;
            let ms: i64 = row.get(4)?;
            let started: i64 = row.get(5)?;
            let updated_ms: Option<i64> = row.get(7)?;
            let app_version: String = row.get(8)?;
            let meta_json = build_typeless_meta(started, ms, updated_ms, &app_version);
            out.push(Row {
                id,
                kind: row.get(2)?,
                body: if body.trim().is_empty() {
                    String::new()
                } else {
                    body
                },
                ms,
                started,
                local: row.get(6)?,
                meta_json,
            });
        }
    }
    Ok((account.unwrap_or_default(), out))
}

fn recording_path(folder: &Path, id: &str) -> Option<PathBuf> {
    if !is_uuid(id) {
        return None;
    }
    let file = folder.join(format!("{id}.ogg"));
    let meta = fs::symlink_metadata(&file).ok()?;
    if !meta.is_file() || meta.len() == 0 || meta.len() > 64 * 1024 * 1024 {
        return None;
    }
    let canonical = file.canonicalize().ok()?;
    if canonical.parent()? != folder {
        return None;
    }
    Some(canonical)
}

fn valid_ogg(data: &[u8]) -> bool {
    data.starts_with(b"OggS")
        && data.get(28..36) == Some(b"OpusHead")
        && data[data.len().saturating_sub(65536)..]
            .windows(6)
            .rev()
            .find(|p| p.starts_with(b"OggS"))
            .is_some_and(|p| p[5] & 4 != 0)
}

pub(crate) fn read_recording_from(dir: &Path, id: &str) -> Result<Vec<u8>> {
    let folder = dir
        .join("Recordings")
        .canonicalize()
        .map_err(|_| "找不到本机 Typeless 录音目录")?;
    let path = recording_path(&folder, id).ok_or("找不到对应的 Typeless 原音文件")?;
    let data = fs::read(path)?;
    if !valid_ogg(&data) {
        return Err("Typeless 录音文件不完整或格式异常".into());
    }
    Ok(data)
}

pub(crate) fn read_recording(id: &str) -> Result<Vec<u8>> {
    read_recording_from(&root()?, id)
}

pub(crate) fn import(db: &mut Connection, dir: &Path, full: bool) -> Result<usize> {
    let (owner, rows) = rows(&dir.join("typeless.db"), full)?;
    if rows.is_empty() {
        return Ok(0);
    }
    let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    tx.execute(
        "INSERT INTO origin SELECT ?1 WHERE NOT EXISTS(SELECT 1 FROM origin)",
        [&owner],
    )?;
    if tx.query_row("SELECT account FROM origin", [], |r| r.get::<_, String>(0))? != owner {
        return Err("Typeless 账户已变化，已暂停导入".into());
    }
    tx.commit()?;
    let folder = dir.join("Recordings").canonicalize().ok();
    let mut changed = 0;
    for batch in rows.chunks(64) {
        let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        {
            let mut omitted = tx.prepare_cached("SELECT 1 FROM omitted WHERE id=?1")?;
            let mut known_audio = tx.prepare_cached("SELECT has_audio FROM entries WHERE id=?1")?;
            let mut upsert = tx.prepare_cached(
                "INSERT INTO entries(id,source,kind,started,ms,body,has_audio,meta_json,updated)
                VALUES(?1,'typeless',?2,?3,?4,?5,?6,?7,?3+?4) ON CONFLICT(id) DO UPDATE SET kind=excluded.kind,
                started=excluded.started,ms=excluded.ms,body=excluded.body,has_audio=excluded.has_audio,
                meta_json=CASE WHEN excluded.meta_json<>'' THEN excluded.meta_json ELSE entries.meta_json END,
                updated=CAST(unixepoch('subsec')*1000 AS INTEGER)
                WHERE (kind,started,ms,body,has_audio)<>(excluded.kind,excluded.started,excluded.ms,excluded.body,excluded.has_audio)
                   OR (excluded.meta_json<>'' AND entries.meta_json<>excluded.meta_json)",
            )?;
            for row in batch {
                if omitted
                    .query_row([&row.id], |r| r.get::<_, i64>(0))
                    .optional()?
                    .is_some()
                {
                    continue;
                }
                // 已确认有原音的不再逐个去磁盘核对（全量扫描时上万次 canonicalize）。
                // 文件后来被删，只会在播放时提示找不到原音。
                let already = known_audio
                    .query_row([&row.id], |r| r.get::<_, bool>(0))
                    .optional()?
                    .unwrap_or(false);
                let has_audio = row.local
                    && (already
                        || folder
                            .as_deref()
                            .and_then(|p| recording_path(p, &row.id))
                            .is_some());
                if !has_audio && row.body.is_empty() {
                    continue;
                }
                changed += upsert.execute(params![
                    row.id,
                    row.kind,
                    row.started,
                    row.ms,
                    row.body,
                    has_audio,
                    row.meta_json
                ])?;
            }
        }
        tx.commit()?;
    }
    Ok(changed)
}
