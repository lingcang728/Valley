//! 跨端共享云同步引擎（`POST /sync` 一次完成推送 + 拉取）：
//! - 推送前快照待上传列表 `(tbl, id, updated)`；上传成功后仅删 `updated <= sent_updated`，保证上传期间的新改动绝不丢失。
//! - 从云端拉下来的改动只应用到本地，不写回 `sync_outbox`，绝不循环互传。
//! - 冲突解决：LWW（`updated` 晚的赢，相同比 `device` 字典序）；`history` / `word` / `context` / `suggestion` 四表一致。
//! - 删除留墓碑、正文清空；断网或超时保留队列，下次自动补传。

use std::path::Path;
use std::time::Duration;

use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use valley_text::dict::{SyncContextGroup, SyncSuggestion, WordEntry, WordState, WordsFile};

use crate::history;
use crate::words;
pub mod lan;

pub const DEFAULT_ENDPOINT: &str = "https://valley.lingcang.page";
const PUSH_BATCH: usize = 100;
const PULL_LIMIT: usize = 300;
const MAX_PAGES_PER_RUN: usize = 60;

#[derive(Clone, Debug)]
pub struct SyncConfig {
    pub endpoint: String,
    pub token: String,
    pub owner_id: String,
    pub device_id: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct SyncState {
    pub last_sync_at: i64,
    pub last_error: String,
    #[serde(default)]
    pub retry_at: i64,
    pub pending: i64,
    pub cursor: i64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct SyncReport {
    pub pushed: usize,
    pub pulled: usize,
    pub words_changed: bool,
    pub history_changed: bool,
    pub cursor: i64,
    pub synced_at: i64,
    pub pending: i64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct WireRowIn {
    pub tbl: String,
    pub id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data: Option<serde_json::Value>,
    #[serde(rename = "updatedAt")]
    pub updated_at: i64,
    pub deleted: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct WireRowOut {
    pub tbl: String,
    pub id: String,
    #[serde(default)]
    pub data: Option<serde_json::Value>,
    #[serde(rename = "updatedAt")]
    pub updated_at: i64,
    #[serde(rename = "deviceId")]
    pub device_id: String,
    #[serde(default)]
    pub deleted: bool,
    pub seq: i64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct WireAck {
    pub index: usize,
    pub status: String,
    #[serde(default)]
    pub seq: Option<i64>,
    #[serde(default)]
    pub reason: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct SyncRequest {
    #[serde(rename = "deviceId")]
    pub device_id: String,
    pub cursor: i64,
    pub limit: usize,
    pub rows: Vec<WireRowIn>,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct SyncResponse {
    #[serde(default)]
    pub ok: bool,
    #[serde(default)]
    pub acks: Vec<WireAck>,
    #[serde(default)]
    pub rows: Vec<WireRowOut>,
    #[serde(default)]
    pub cursor: i64,
    #[serde(default)]
    pub more: bool,
    #[serde(skip)]
    pub retry_secs: Option<u64>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct HistoryPayload {
    source: String,
    kind: String,
    started: i64,
    ms: i64,
    raw: String,
    draft: String,
    body: String,
    meta_json: String,
    #[serde(default)]
    owner: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct WordPayload {
    canonical: String,
    #[serde(default)]
    aliases: Vec<String>,
    #[serde(default)]
    state: WordState,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct ContextPayload {
    #[serde(default)]
    triggers: Vec<String>,
    #[serde(default)]
    terms: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct SuggestionPayload {
    wrong: String,
    right: String,
    #[serde(default)]
    count: u32,
    #[serde(default)]
    last: String,
    #[serde(default)]
    app: String,
}

fn get_meta(db: &Connection, key: &str) -> String {
    db.query_row("SELECT value FROM sync_meta WHERE key=?1", [key], |r| r.get(0))
        .optional()
        .ok()
        .flatten()
        .unwrap_or_default()
}

fn set_meta(db: &Connection, key: &str, value: &str) -> Result<(), String> {
    db.execute(
        "INSERT OR REPLACE INTO sync_meta(key, value) VALUES(?1, ?2)",
        params![key, value],
    )
    .map_err(|e| format!("写同步状态失败：{e}"))?;
    Ok(())
}

/// 读取当前同步状态（上次时间、错误、待上传条数、游标）。
/// 同时顺手补录因异常/掉电未能进入 `sync_outbox` 的本机词典改动，确保 `pending` 计数如实反映。
pub fn read_state(data_dir: &Path, owner: &str, device: &str) -> Result<SyncState, String> {
    let mut db = history::open(&data_dir.join("history.sqlite3"), owner, device, false)
        .map_err(|e| format!("打开历史库失败：{e}"))?;
    if get_meta(&db, "bootstrapped") == "1" {
        if let Ok(words_file) = words::load_file(data_dir, device, false) {
            let _ = reconcile_local_words_outbox(&mut db, &words_file, device);
        }
    }
    Ok(read_state_db(&db))
}

/// 将本机词典快照中尚未登记的改动补入队列。入队进度与队列同事务落盘，
/// 网络回执只负责移除对应行，翻页、查看状态和断网重试都不会复活已确认的批次。
/// 解决「`words.json` 写盘成功但 `sync_outbox` 入队失败或中途掉电」导致的漏传风险；
/// 只扫描 `row.device == device`，绝不回传远端拉取的行。
pub fn reconcile_local_words_outbox(
    db: &mut Connection,
    words_file: &WordsFile,
    device: &str,
) -> Result<usize, String> {
    if device.is_empty() {
        return Ok(0);
    }
    let enqueued_ts = get_meta(db, "words_enqueued_ts").parse::<i64>()
        .or_else(|_| get_meta(db, "words_acked_ts").parse()).unwrap_or(0);
    let mut missing: Vec<(&'static str, &str, i64)> = Vec::new();
    for w in &words_file.words {
        if w.device == device && w.updated > enqueued_ts {
            missing.push(("word", &w.id, w.updated));
        }
    }
    for c in &words_file.contexts {
        if c.device == device && c.updated > enqueued_ts {
            missing.push(("context", &c.id, c.updated));
        }
    }
    for s in &words_file.suggestions {
        if s.device == device && s.updated > enqueued_ts {
            missing.push(("suggestion", &s.id, s.updated));
        }
    }
    if missing.is_empty() {
        return Ok(0);
    }
    let tx = db.transaction().map_err(|e| format!("补录词典队列事务失败：{e}"))?;
    {
        let mut stmt = tx
            .prepare(
                "INSERT INTO sync_outbox(tbl, id, updated) VALUES(?1, ?2, ?3)
                 ON CONFLICT(tbl, id) DO UPDATE SET updated = max(excluded.updated, sync_outbox.updated)",
            )
            .map_err(|e| format!("准备补录词典队列失败：{e}"))?;
        for (tbl, id, updated) in &missing {
            stmt.execute(params![tbl, id, updated])
                .map_err(|e| format!("补录词典队列失败：{e}"))?;
        }
    }
    let latest = missing.iter().map(|row| row.2).max().unwrap_or(enqueued_ts);
    // 同步与设置页可能同时补录，旧快照不能把进度倒退。
    tx.execute(
        "INSERT INTO sync_meta(key,value) VALUES('words_enqueued_ts',?1)
         ON CONFLICT(key) DO UPDATE SET value=excluded.value WHERE CAST(sync_meta.value AS INTEGER) < ?1",
        [latest],
    ).map_err(|e| format!("写词典入队进度失败：{e}"))?;
    tx.commit().map_err(|e| format!("提交补录词典队列失败：{e}"))?;
    Ok(missing.len())
}

pub fn read_state_db(db: &Connection) -> SyncState {
    let last_sync_at = get_meta(db, "last_sync_at").parse().unwrap_or(0);
    let last_error = get_meta(db, "last_error");
    let cursor = get_meta(db, "cursor").parse().unwrap_or(0);
    let pending: i64 = db
        .query_row("SELECT count(*) FROM sync_outbox", [], |r| r.get(0))
        .unwrap_or(0);
    SyncState {
        last_sync_at,
        last_error,
        retry_at: get_meta(db, "retry_at").parse().unwrap_or(0),
        pending,
        cursor,
    }
}

/// 首次开启云同步时，将本机已有的山谷历史、删除墓碑和词典全部登记进待上传队列（幂等，只做一次）。
pub fn bootstrap_outbox_if_needed(db: &mut Connection, words_file: &WordsFile) -> Result<(), String> {
    if get_meta(db, "bootstrapped") == "1" {
        return Ok(());
    }
    let tx = db.transaction().map_err(|e| format!("同步初始化事务失败：{e}"))?;
    tx.execute(
        "INSERT INTO sync_outbox(tbl, id, updated)
         SELECT 'history', id, CASE WHEN updated > 0 THEN updated ELSE started + ms END
         FROM entries WHERE source IN ('valley','phone')
         ON CONFLICT(tbl, id) DO UPDATE SET updated = max(excluded.updated, sync_outbox.updated)",
        [],
    )
    .map_err(|e| format!("历史入队失败：{e}"))?;
    tx.execute(
        "INSERT INTO sync_outbox(tbl, id, updated)
         SELECT 'history', id, updated FROM tombstones WHERE 1
         ON CONFLICT(tbl, id) DO UPDATE SET updated = max(excluded.updated, sync_outbox.updated)",
        [],
    )
    .map_err(|e| format!("墓碑入队失败：{e}"))?;
    {
        let mut stmt = tx
            .prepare(
                "INSERT INTO sync_outbox(tbl, id, updated) VALUES(?1, ?2, ?3)
                 ON CONFLICT(tbl, id) DO UPDATE SET updated = max(excluded.updated, sync_outbox.updated)",
            )
            .map_err(|e| format!("词典入队准备失败：{e}"))?;
        for w in &words_file.words {
            stmt.execute(params!["word", w.id, w.updated.max(1)])
                .map_err(|e| format!("词条入队失败：{e}"))?;
        }
        for c in &words_file.contexts {
            stmt.execute(params!["context", c.id, c.updated.max(1)])
                .map_err(|e| format!("语境组入队失败：{e}"))?;
        }
        for s in &words_file.suggestions {
            stmt.execute(params!["suggestion", s.id, s.updated.max(1)])
                .map_err(|e| format!("建议入队失败：{e}"))?;
        }
    }
    tx.execute(
        "INSERT OR REPLACE INTO sync_meta(key, value) VALUES('bootstrapped', '1')",
        [],
    )
    .map_err(|e| format!("写入初始化标记失败：{e}"))?;
    tx.commit().map_err(|e| format!("提交同步初始化失败：{e}"))?;
    Ok(())
}

/// 使用 HTTP 传输执行一次完整同步（循环直到推完队列且拉完分页）。
pub fn sync_http(data_dir: &Path, cfg: &SyncConfig) -> Result<SyncReport, String> {
    if cfg.token.trim().is_empty() {
        return Err("请先填写同步令牌".into());
    }
    let endpoint = cfg.endpoint.trim().trim_end_matches('/');
    if endpoint.is_empty() {
        return Err("同步地址为空".into());
    }
    let url = format!("{endpoint}/sync");
    let token = cfg.token.trim().to_string();
    sync_with_transport(data_dir, &cfg.owner_id, &cfg.device_id, |req| {
        post_sync_http(&url, &token, req)
    })
}

fn post_sync_http(url: &str, token: &str, req: &SyncRequest) -> Result<SyncResponse, String> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .timeout_global(Some(Duration::from_secs(15)))
        .max_idle_connections(0)
        .build()
        .into();
    let res = agent
        .post(url)
        .header("User-Agent", "Valley/1.0")
        .header("Content-Type", "application/json")
        .header("Authorization", &format!("Bearer {token}"))
        .send_json(req);
    match res {
        Ok(mut resp) => match resp.status().as_u16() {
            200 => resp.body_mut().read_json::<SyncResponse>().map_err(|e| format!("同步返回格式异常：{e}")),
            401 => Err("令牌不对".into()),
            429 => {
                let seconds = resp.headers().get("retry-after").and_then(|h| h.to_str().ok())
                    .and_then(|s| s.parse::<u64>().ok()).unwrap_or(60).clamp(1, 86_400);
                let daily = resp.body_mut().read_json::<serde_json::Value>()
                    .is_ok_and(|v| v["code"] == "daily_limit");
                if daily {
                    Ok(SyncResponse { retry_secs: Some(seconds), ..Default::default() })
                } else {
                    Err("同步请求过于频繁，请稍后重试".into())
                }
            }
            code if code >= 500 => Err(format!("同步服务暂时不可用（HTTP {code}）")),
            code => Err(format!("同步请求被拒绝（HTTP {code}）")),
        },
        Err(ureq::Error::Timeout(_)) => Err("同步超时，连不上服务器".into()),
        Err(_) => Err("连不上同步服务器".into()),
    }
}

/// 可注入传输层的同步核心（便于离线单测完整模拟双设备、断网、重试、并发修改与冲突）。
pub fn sync_with_transport(
    data_dir: &Path,
    owner: &str,
    device: &str,
    mut transport: impl FnMut(&SyncRequest) -> Result<SyncResponse, String>,
) -> Result<SyncReport, String> {
    words::migrate_if_needed(data_dir, device)?;
    let mut words_file = words::load_file(data_dir, device, false)?;
    let mut db = history::open(&data_dir.join("history.sqlite3"), owner, device, false)
        .map_err(|e| format!("历史库打开失败：{e}"))?;

    bootstrap_outbox_if_needed(&mut db, &words_file)?;
    const QUOTA: &str = "今日云同步额度已用完";
    let retry_at = get_meta(&db, "retry_at").parse::<i64>().unwrap_or(0);
    if retry_at > crate::now_ms() {
        return Err(QUOTA.into());
    }
    if retry_at != 0 {
        set_meta(&db, "retry_at", "0")?;
    }

    let mut report = SyncReport::default();
    let mut cursor: i64 = get_meta(&db, "cursor").parse().unwrap_or(0);

    for _page in 0..MAX_PAGES_PER_RUN {
        // 每轮推送前重新读盘并补录可能漏入队的本机词典改动，确保写盘成功但入队失败/掉电的改动自动补传。
        words_file = words::load_file(data_dir, device, false)?;
        reconcile_local_words_outbox(&mut db, &words_file, device)?;
        let batch = load_outbox_batch(&db, &words_file, PUSH_BATCH)?;
        let sent_keys: Vec<(String, String, i64)> = batch.iter().map(|b| (b.tbl.clone(), b.id.clone(), b.outbox_updated)).collect();
        let wire_rows: Vec<WireRowIn> = batch.into_iter().map(|b| b.wire).collect();

        let req = SyncRequest {
            device_id: device.to_string(),
            cursor,
            limit: PULL_LIMIT,
            rows: wire_rows,
        };
        let resp = match transport(&req) {
            Ok(r) if r.retry_secs.is_some() => {
                let retry_at = crate::now_ms() + (r.retry_secs.unwrap_or(60) as i64 + 2) * 1000;
                set_meta(&db, "retry_at", &retry_at.to_string())?;
                set_meta(&db, "last_error", QUOTA)?;
                return Err(QUOTA.into());
            }
            Ok(r) if r.ok => r,
            Ok(_) => return Err("同步返回结果无效".into()),
            Err(e) => {
                let _ = set_meta(&db, "last_error", &e);
                return Err(e);
            }
        };

        // 1. 仅从待上传移除已确认且在上传期间未被再次修改的行。
        if !sent_keys.is_empty() {
            let tx = db.transaction().map_err(|e| format!("更新待上传队列失败：{e}"))?;
            for ack in &resp.acks {
                if matches!(ack.status.as_str(), "applied" | "conflict") {
                    if let Some((tbl, id, sent_updated)) = sent_keys.get(ack.index) {
                        tx.execute(
                            "DELETE FROM sync_outbox WHERE tbl=?1 AND id=?2 AND updated<=?3",
                            params![tbl, id, sent_updated],
                        )
                        .map_err(|e| format!("清理待上传行失败：{e}"))?;
                        if ack.status == "applied" {
                            report.pushed += 1;
                        }
                    }
                }
            }
            tx.commit().map_err(|e| format!("提交待上传清理失败：{e}"))?;
        }

        // 2. 应用远端拉回的改动（绝不再写入 sync_outbox）；若含词典改动，合并前再读一次盘避免覆盖上传途中本机刚写的词。
        if !resp.rows.is_empty() {
            let has_word_rows = resp
                .rows
                .iter()
                .any(|r| matches!(r.tbl.as_str(), "word" | "context" | "suggestion"));
            // 直连和云端都在本地写事务内重新读词典、合并并落盘，避免两条通道覆盖彼此。
            let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
                .map_err(|e| format!("应用远端改动事务失败：{e}"))?;
            if has_word_rows {
                words_file = words::load_file(data_dir, device, false)?;
            }
            let mut page_words_dirty = false;
            for row in &resp.rows {
                match row.tbl.as_str() {
                    "history" => {
                        if apply_remote_history(&tx, row, owner)? {
                            report.history_changed = true;
                        }
                    }
                    "word" => {
                        if apply_remote_word(&mut words_file, row) {
                            page_words_dirty = true;
                        }
                    }
                    "context" => {
                        if apply_remote_context(&mut words_file, row) {
                            page_words_dirty = true;
                        }
                    }
                    "suggestion" => {
                        if apply_remote_suggestion(&mut words_file, row) {
                            page_words_dirty = true;
                        }
                    }
                    _ => {}
                }
                report.pulled += 1;
            }
            if page_words_dirty {
                words::write_atomic(data_dir, &words_file)?;
                report.words_changed = true;
            }
            tx.commit().map_err(|e| format!("提交远端历史改动失败：{e}"))?;
        }

        if resp.cursor > cursor {
            cursor = resp.cursor;
            set_meta(&db, "cursor", &cursor.to_string())?;
        }

        let remaining: i64 = db
            .query_row("SELECT count(*) FROM sync_outbox", [], |r| r.get(0))
            .unwrap_or(0);
        // 如果刚刚本批有行因被拒或上传期间新改仍留着，避免无止境死循环
        let made_progress = !sent_keys.is_empty()
            && resp
                .acks
                .iter()
                .any(|a| matches!(a.status.as_str(), "applied" | "conflict"));
        if !resp.more && (remaining == 0 || !made_progress) {
            break;
        }
    }

    let now = crate::now_ms();
    set_meta(&db, "last_sync_at", &now.to_string())?;
    set_meta(&db, "last_error", "")?;
    report.cursor = cursor;
    report.synced_at = now;
    report.pending = db
        .query_row("SELECT count(*) FROM sync_outbox", [], |r| r.get(0))
        .unwrap_or(0);
    Ok(report)
}

struct OutboxItem {
    tbl: String,
    id: String,
    outbox_updated: i64,
    wire: WireRowIn,
}

fn load_outbox_batch(db: &Connection, words_file: &WordsFile, limit: usize) -> Result<Vec<OutboxItem>, String> {
    let mut stmt = db
        .prepare("SELECT tbl, id, updated FROM sync_outbox ORDER BY updated ASC LIMIT ?1")
        .map_err(|e| format!("读取待上传队列失败：{e}"))?;
    let queued: Vec<(String, String, i64)> = stmt
        .query_map([limit as i64], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .map_err(|e| format!("遍历待上传队列失败：{e}"))?
        .collect::<rusqlite::Result<_>>()
        .map_err(|e| format!("收集待上传队列失败：{e}"))?;

    let mut out = Vec::with_capacity(queued.len());
    for (tbl, id, outbox_updated) in queued {
        let wire = match tbl.as_str() {
            "history" => build_history_wire(db, &id, outbox_updated)?,
            "word" => build_word_wire(words_file, &id, outbox_updated),
            "context" => build_context_wire(words_file, &id, outbox_updated),
            "suggestion" => build_suggestion_wire(words_file, &id, outbox_updated),
            _ => None,
        };
        if let Some(w) = wire {
            out.push(OutboxItem {
                tbl,
                id,
                outbox_updated,
                wire: w,
            });
        } else {
            // 孤儿队列项（例如对应记录已被手工清理），直接移除以免阻塞队列。
            let _ = db.execute("DELETE FROM sync_outbox WHERE tbl=?1 AND id=?2 AND updated<=?3", params![tbl, id, outbox_updated]);
        }
    }
    Ok(out)
}

fn build_history_wire(db: &Connection, id: &str, fallback_ts: i64) -> Result<Option<WireRowIn>, String> {
    let live: Option<(String, String, i64, i64, String, String, String, String, i64, String)> = db
        .query_row(
            "SELECT source, kind, started, ms, raw, draft, body, meta_json, updated, owner
             FROM entries WHERE id=?1 AND source IN ('valley','phone')",
            [id],
            |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                    r.get(6)?,
                    r.get(7)?,
                    r.get(8)?,
                    r.get(9)?,
                ))
            },
        )
        .optional()
        .map_err(|e| format!("读取历史行失败：{e}"))?;
    if let Some((source, kind, started, ms, raw, draft, body, meta_json, updated, owner)) = live {
        let payload = HistoryPayload {
            source,
            kind,
            started,
            ms,
            raw,
            draft,
            body,
            meta_json,
            owner,
        };
        return Ok(Some(WireRowIn {
            tbl: "history".into(),
            id: id.to_string(),
            data: Some(serde_json::to_value(payload).unwrap_or_default()),
            updated_at: updated.max(fallback_ts).max(1),
            deleted: false,
        }));
    }
    let tomb: Option<i64> = db
        .query_row("SELECT updated FROM tombstones WHERE id=?1", [id], |r| r.get(0))
        .optional()
        .map_err(|e| format!("读取墓碑失败：{e}"))?;
    if let Some(updated) = tomb {
        return Ok(Some(WireRowIn {
            tbl: "history".into(),
            id: id.to_string(),
            data: None,
            updated_at: updated.max(fallback_ts).max(1),
            deleted: true,
        }));
    }
    Ok(None)
}

fn build_word_wire(file: &WordsFile, id: &str, fallback_ts: i64) -> Option<WireRowIn> {
    let w = file.words.iter().find(|x| x.id == id)?;
    let data = if w.deleted {
        None
    } else {
        Some(
            serde_json::to_value(WordPayload {
                canonical: w.canonical.clone(),
                aliases: w.aliases.clone(),
                state: w.state,
            })
            .unwrap_or_default(),
        )
    };
    Some(WireRowIn {
        tbl: "word".into(),
        id: w.id.clone(),
        data,
        updated_at: w.updated.max(fallback_ts).max(1),
        deleted: w.deleted,
    })
}

fn build_context_wire(file: &WordsFile, id: &str, fallback_ts: i64) -> Option<WireRowIn> {
    let c = file.contexts.iter().find(|x| x.id == id)?;
    let data = if c.deleted {
        None
    } else {
        Some(
            serde_json::to_value(ContextPayload {
                triggers: c.triggers.clone(),
                terms: c.terms.clone(),
            })
            .unwrap_or_default(),
        )
    };
    Some(WireRowIn {
        tbl: "context".into(),
        id: c.id.clone(),
        data,
        updated_at: c.updated.max(fallback_ts).max(1),
        deleted: c.deleted,
    })
}

fn build_suggestion_wire(file: &WordsFile, id: &str, fallback_ts: i64) -> Option<WireRowIn> {
    let s = file.suggestions.iter().find(|x| x.id == id)?;
    let data = if s.deleted {
        None
    } else {
        Some(
            serde_json::to_value(SuggestionPayload {
                wrong: s.wrong.clone(),
                right: s.right.clone(),
                count: s.count,
                last: s.last.clone(),
                app: s.app.clone(),
            })
            .unwrap_or_default(),
        )
    };
    Some(WireRowIn {
        tbl: "suggestion".into(),
        id: s.id.clone(),
        data,
        updated_at: s.updated.max(fallback_ts).max(1),
        deleted: s.deleted,
    })
}

fn remote_wins(remote_ts: i64, remote_dev: &str, local_ts: i64, local_dev: &str) -> bool {
    (remote_ts, remote_dev) > (local_ts, local_dev)
}

fn apply_remote_history(tx: &Connection, row: &WireRowOut, default_owner: &str) -> Result<bool, String> {
    let local_live: Option<(i64, String)> = tx
        .query_row("SELECT updated, device FROM entries WHERE id=?1", [&row.id], |r| Ok((r.get(0)?, r.get(1)?)))
        .optional()
        .map_err(|e| format!("查本地历史失败：{e}"))?;
    let local_tomb: Option<(i64, String)> = tx
        .query_row("SELECT updated, device FROM tombstones WHERE id=?1", [&row.id], |r| Ok((r.get(0)?, r.get(1)?)))
        .optional()
        .map_err(|e| format!("查本地墓碑失败：{e}"))?;

    let (local_ts, local_dev) = match (local_live, local_tomb) {
        (Some(a), Some(b)) => if (a.0, a.1.as_str()) >= (b.0, b.1.as_str()) { a } else { b },
        (Some(a), None) => a,
        (None, Some(b)) => b,
        (None, None) => (0, String::new()),
    };

    if local_ts > 0 && !remote_wins(row.updated_at, &row.device_id, local_ts, &local_dev) {
        return Ok(false);
    }

    if row.deleted {
        tx.execute("DELETE FROM entries WHERE id=?1", [&row.id])
            .map_err(|e| format!("应用远端删除失败：{e}"))?;
        tx.execute(
            "INSERT OR REPLACE INTO tombstones(id, updated, owner, device) VALUES(?1, ?2, ?3, ?4)",
            params![row.id, row.updated_at, default_owner, row.device_id],
        )
        .map_err(|e| format!("写入远端墓碑失败：{e}"))?;
        return Ok(true);
    }

    let Some(data) = row.data.clone() else {
        return Ok(false);
    };
    let Ok(p) = serde_json::from_value::<HistoryPayload>(data) else {
        return Ok(false);
    };
    let source = if p.source == "phone" { "phone" } else { "valley" };
    let owner = if p.owner.is_empty() { default_owner } else { p.owner.as_str() };
    tx.execute("DELETE FROM tombstones WHERE id=?1", [&row.id])
        .map_err(|e| format!("清理旧墓碑失败：{e}"))?;
    tx.execute(
        "INSERT OR REPLACE INTO entries(id,source,kind,started,ms,raw,draft,body,has_audio,meta_json,updated,owner,device)
         VALUES(?1,?2,?3,?4,?5,?6,?7,?8,0,?9,?10,?11,?12)",
        params![
            row.id,
            source,
            p.kind,
            p.started,
            p.ms.max(1),
            p.raw,
            p.draft,
            p.body,
            p.meta_json,
            row.updated_at,
            owner,
            row.device_id,
        ],
    )
    .map_err(|e| format!("写入远端历史失败：{e}"))?;
    Ok(true)
}

fn apply_remote_word(file: &mut WordsFile, row: &WireRowOut) -> bool {
    if row.deleted {
        let entry = WordEntry {
            id: row.id.clone(),
            canonical: file
                .words
                .iter()
                .find(|w| w.id == row.id)
                .map(|w| w.canonical.clone())
                .unwrap_or_else(|| row.id.clone()),
            aliases: Vec::new(),
            state: WordState::Active,
            updated: row.updated_at,
            deleted: true,
            device: row.device_id.clone(),
        };
        return words::merge_remote_word(file, entry);
    }
    let Some(data) = row.data.clone() else { return false };
    let Ok(p) = serde_json::from_value::<WordPayload>(data) else { return false };
    words::merge_remote_word(
        file,
        WordEntry {
            id: row.id.clone(),
            canonical: p.canonical,
            aliases: p.aliases,
            state: p.state,
            updated: row.updated_at,
            deleted: false,
            device: row.device_id.clone(),
        },
    )
}

fn apply_remote_context(file: &mut WordsFile, row: &WireRowOut) -> bool {
    if row.deleted {
        return words::merge_remote_context(
            file,
            SyncContextGroup {
                id: row.id.clone(),
                triggers: Vec::new(),
                terms: Vec::new(),
                updated: row.updated_at,
                deleted: true,
                device: row.device_id.clone(),
            },
        );
    }
    let Some(data) = row.data.clone() else { return false };
    let Ok(p) = serde_json::from_value::<ContextPayload>(data) else { return false };
    words::merge_remote_context(
        file,
        SyncContextGroup {
            id: row.id.clone(),
            triggers: p.triggers,
            terms: p.terms,
            updated: row.updated_at,
            deleted: false,
            device: row.device_id.clone(),
        },
    )
}

fn apply_remote_suggestion(file: &mut WordsFile, row: &WireRowOut) -> bool {
    if row.deleted {
        return words::merge_remote_suggestion(
            file,
            SyncSuggestion {
                id: row.id.clone(),
                wrong: String::new(),
                right: String::new(),
                count: 0,
                last: String::new(),
                app: String::new(),
                updated: row.updated_at,
                deleted: true,
                device: row.device_id.clone(),
            },
        );
    }
    let Some(data) = row.data.clone() else { return false };
    let Ok(p) = serde_json::from_value::<SuggestionPayload>(data) else { return false };
    words::merge_remote_suggestion(
        file,
        SyncSuggestion {
            id: row.id.clone(),
            wrong: p.wrong,
            right: p.right,
            count: p.count.max(1),
            last: p.last,
            app: p.app,
            updated: row.updated_at,
            deleted: false,
            device: row.device_id.clone(),
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    #[derive(Default)]
    struct FakeServer {
        seq: i64,
        rows: BTreeMap<(String, String), WireRowOut>,
    }

    impl FakeServer {
        fn handle(&mut self, req: &SyncRequest) -> SyncResponse {
            let mut acks = Vec::new();
            let mut applied_seqs = std::collections::HashSet::new();
            let mut conflict_old = std::collections::HashSet::new();
            for (index, r) in req.rows.iter().enumerate() {
                let key = (r.tbl.clone(), r.id.clone());
                let wins = match self.rows.get(&key) {
                    Some(cur) => (r.updated_at, req.device_id.as_str()) >= (cur.updated_at, cur.device_id.as_str()),
                    None => true,
                };
                if wins {
                    self.seq += 1;
                    let row = WireRowOut {
                        tbl: r.tbl.clone(),
                        id: r.id.clone(),
                        data: if r.deleted { None } else { r.data.clone() },
                        updated_at: r.updated_at,
                        device_id: req.device_id.clone(),
                        deleted: r.deleted,
                        seq: self.seq,
                    };
                    self.rows.insert(key, row);
                    applied_seqs.insert(self.seq);
                    acks.push(WireAck { index, status: "applied".into(), seq: Some(self.seq), reason: None });
                } else {
                    let cur_seq = self.rows[&key].seq;
                    if cur_seq <= req.cursor {
                        conflict_old.insert(cur_seq);
                    }
                    acks.push(WireAck { index, status: "conflict".into(), seq: Some(cur_seq), reason: None });
                }
            }
            let mut pulled: Vec<WireRowOut> = self
                .rows
                .values()
                .filter(|r| (r.seq > req.cursor && !applied_seqs.contains(&r.seq)) || conflict_old.contains(&r.seq))
                .cloned()
                .collect();
            pulled.sort_by_key(|r| r.seq);
            SyncResponse {
                ok: true,
                acks,
                rows: pulled,
                cursor: self.seq,
                more: false,
                retry_secs: None,
            }
        }
    }

    #[test]
    fn two_devices_sync_history_words_deletes_and_offline_retry() {
        let root = std::env::temp_dir().join(format!("valley-sync-test-{}", crate::new_id()));
        let pc_dir = root.join("pc");
        let ph_dir = root.join("phone");
        std::fs::create_dir_all(&pc_dir).unwrap();
        std::fs::create_dir_all(&ph_dir).unwrap();
        let mut srv = FakeServer::default();

        // 1. 电脑写 1 条历史 + 1 个词条，同步上云
        {
            let mut db = history::open(&pc_dir.join("history.sqlite3"), "u", "pc", false).unwrap();
            history::insert_entry(
                &mut db,
                &history::NewEntry {
                    source: "valley".into(),
                    kind: "deep".into(),
                    started: 1_798_000_001_000,
                    ms: 2500,
                    raw: "电脑原话".into(),
                    draft: "电脑原话".into(),
                    body: "电脑整理稿".into(),
                    meta_json: "{}".into(),
                },
                "u",
                "pc",
                true,
            )
            .unwrap();
            words::migrate_if_needed(&pc_dir, "pc").unwrap();
            let mut wf = words::load_file(&pc_dir, "pc", false).unwrap();
            let dirty = words::save_word(&mut wf, "SyncMagic", vec!["森克魔".into()], WordState::Active, None, "pc").unwrap();
            words::write_atomic(&pc_dir, &wf).unwrap();
            for d in dirty {
                history::enqueue_outbox(&db, d.tbl, &d.id, d.updated).unwrap();
            }
        }
        let r_pc = sync_with_transport(&pc_dir, "u", "pc", |req| Ok(srv.handle(req))).unwrap();
        assert!(r_pc.pushed >= 2 && r_pc.pending == 0);

        // 2. 手机飞行模式（同步失败）期间说了 3 句，恢复网络后全部补传且无重复，并拉到电脑记录和词条
        {
            let mut db = history::open(&ph_dir.join("history.sqlite3"), "u", "phone", false).unwrap();
            for i in 0..3 {
                history::insert_entry(
                    &mut db,
                    &history::NewEntry {
                        source: "phone".into(),
                        kind: "deep".into(),
                        started: 1_798_000_010_000 + i * 1000,
                        ms: 1500,
                        raw: format!("离线第{i}句"),
                        draft: format!("离线第{i}句"),
                        body: format!("离线第{i}句。"),
                        meta_json: "{}".into(),
                    },
                    "u",
                    "phone",
                    true,
                )
                .unwrap();
            }
        }
        assert!(sync_with_transport(&ph_dir, "u", "phone", |_| Err("断网".into())).is_err());
        assert_eq!(read_state(&ph_dir, "u", "phone").unwrap().last_error, "断网");

        let r_ph = sync_with_transport(&ph_dir, "u", "phone", |req| Ok(srv.handle(req))).unwrap();
        assert!(r_ph.history_changed && r_ph.words_changed && r_ph.pending == 0);
        let ph_db = history::open(&ph_dir.join("history.sqlite3"), "u", "phone", false).unwrap();
        assert_eq!(history::list_valley_entries(&ph_db, "all", "", 0, 20).unwrap().total, 4);
        let ph_words = words::load_file(&ph_dir, "phone", false).unwrap();
        assert_eq!(valley_text::dict::Dict::from_words(&ph_words).apply("用森克魔").0, "用SyncMagic");

        // 3. 手机删掉电脑那条历史，电脑同步后两边都删
        {
            let mut db = history::open(&ph_dir.join("history.sqlite3"), "u", "phone", false).unwrap();
            history::delete_entry(&mut db, "v-1798000001000", "u", "phone", true).unwrap();
        }
        sync_with_transport(&ph_dir, "u", "phone", |req| Ok(srv.handle(req))).unwrap();
        let r_pc2 = sync_with_transport(&pc_dir, "u", "pc", |req| Ok(srv.handle(req))).unwrap();
        assert!(r_pc2.history_changed);
        let pc_db = history::open(&pc_dir.join("history.sqlite3"), "u", "pc", false).unwrap();
        assert_eq!(history::list_valley_entries(&pc_db, "all", "", 0, 20).unwrap().total, 3);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn edit_during_inflight_push_stays_in_outbox() {
        let root = std::env::temp_dir().join(format!("valley-sync-inflight-{}", crate::new_id()));
        std::fs::create_dir_all(&root).unwrap();
        let mut srv = FakeServer::default();
        words::migrate_if_needed(&root, "pc").unwrap();
        {
            let db = history::open(&root.join("history.sqlite3"), "u", "pc", false).unwrap();
            let mut wf = words::load_file(&root, "pc", false).unwrap();
            let dirty = words::save_word(&mut wf, "Alpha", vec!["a1".into()], WordState::Active, None, "pc").unwrap();
            words::write_atomic(&root, &wf).unwrap();
            for d in dirty {
                history::enqueue_outbox(&db, d.tbl, &d.id, d.updated).unwrap();
            }
        }
        let mut mutated = false;
        let report = sync_with_transport(&root, "u", "pc", |req| {
            let resp = srv.handle(req);
            if !mutated && req.rows.iter().any(|r| r.id == "alpha") {
                mutated = true;
                // 模拟上传途中用户再次修改了 Alpha
                let db = history::open(&root.join("history.sqlite3"), "u", "pc", false).unwrap();
                let mut wf = words::load_file(&root, "pc", false).unwrap();
                let dirty = words::save_word(&mut wf, "Alpha", vec!["a1".into(), "a2".into()], WordState::Active, None, "pc").unwrap();
                words::write_atomic(&root, &wf).unwrap();
                for d in dirty {
                    history::enqueue_outbox(&db, d.tbl, &d.id, d.updated).unwrap();
                }
            }
            Ok(resp)
        })
        .unwrap();
        // 因为同步循环会继续把新改动也推上去，最终服务器拿到的是包含 a2 的最新版！
        assert_eq!(report.pending, 0);
        let srv_alpha = srv.rows.get(&("word".into(), "alpha".into())).unwrap();
        let aliases = srv_alpha.data.as_ref().unwrap()["aliases"].as_array().unwrap();
        assert_eq!(aliases.len(), 2, "mid-flight edit must not be lost");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// 显式手动跑真云端端到端联调（不印任何令牌，使用两个临时目录，测完后请由外部清理 D1 测试行）。
    #[test]
    #[ignore = "需要 VALLEY_TEST_TOKEN_FROM_CONFIG=1 并连真云端 valley.lingcang.page"]
    fn live_e2e_sync_against_worker() {
        let cfg_path = std::path::PathBuf::from(std::env::var("APPDATA").unwrap())
            .join("local.valley.voice")
            .join("config.json");
        let cfg_val: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&cfg_path).unwrap()).unwrap();
        let token = cfg_val["sync_token"].as_str().unwrap_or("").trim().to_string();
        assert!(!token.is_empty(), "config.json missing sync_token");

        let root = std::env::temp_dir().join(format!("valley-live-sync-{}", crate::new_id()));
        let pc_dir = root.join("pc");
        let ph_dir = root.join("phone");
        std::fs::create_dir_all(&pc_dir).unwrap();
        std::fs::create_dir_all(&ph_dir).unwrap();

        // 0. 错误令牌必须返回 401「令牌不对」
        let bad_cfg = SyncConfig {
            endpoint: DEFAULT_ENDPOINT.into(),
            token: "wrong-token-000".into(),
            owner_id: "live-test".into(),
            device_id: "pc-live-test".into(),
        };
        let err = sync_http(&pc_dir, &bad_cfg).unwrap_err();
        assert!(err.contains("令牌"), "unexpected error: {err}");

        let pc_cfg = SyncConfig {
            endpoint: DEFAULT_ENDPOINT.into(),
            token: token.clone(),
            owner_id: "live-test".into(),
            device_id: "pc-live-test".into(),
        };
        let ph_cfg = SyncConfig {
            endpoint: DEFAULT_ENDPOINT.into(),
            token,
            owner_id: "live-test".into(),
            device_id: "ph-live-test".into(),
        };

        // 1. 电脑新增 1 条历史 + 1 个词条 -> 同步上云
        {
            let mut db = history::open(&pc_dir.join("history.sqlite3"), "live-test", "pc-live-test", false).unwrap();
            history::insert_entry(
                &mut db,
                &history::NewEntry {
                    source: "valley".into(),
                    kind: "deep".into(),
                    started: 1_798_100_001_000,
                    ms: 2100,
                    raw: "云端联调电脑原话".into(),
                    draft: "云端联调电脑原话".into(),
                    body: "云端联调电脑整理稿".into(),
                    meta_json: "{}".into(),
                },
                "live-test",
                "pc-live-test",
                true,
            )
            .unwrap();
            words::migrate_if_needed(&pc_dir, "pc-live-test").unwrap();
            let mut wf = words::load_file(&pc_dir, "pc-live-test", false).unwrap();
            let dirty = words::save_word(&mut wf, "LiveSyncTerm", vec!["来福同步".into()], WordState::Active, None, "pc-live-test").unwrap();
            words::write_atomic(&pc_dir, &wf).unwrap();
            for d in dirty {
                history::enqueue_outbox(&db, d.tbl, &d.id, d.updated).unwrap();
            }
        }
        let r1 = sync_http(&pc_dir, &pc_cfg).unwrap();
        assert!(r1.pushed >= 2 && r1.pending == 0);

        // 2. 手机同步 -> 收到电脑历史和词条，且本机新增 3 条手机记录上云
        {
            let mut db = history::open(&ph_dir.join("history.sqlite3"), "live-test", "ph-live-test", false).unwrap();
            for i in 0..3 {
                history::insert_entry(
                    &mut db,
                    &history::NewEntry {
                        source: "phone".into(),
                        kind: "deep".into(),
                        started: 1_798_100_010_000 + i * 1000,
                        ms: 1400,
                        raw: format!("云端联调手机第{i}句"),
                        draft: format!("云端联调手机第{i}句"),
                        body: format!("云端联调手机第{i}句。"),
                        meta_json: "{}".into(),
                    },
                    "live-test",
                    "ph-live-test",
                    true,
                )
                .unwrap();
            }
        }
        let r2 = sync_http(&ph_dir, &ph_cfg).unwrap();
        assert!(r2.history_changed && r2.words_changed && r2.pending == 0);
        let ph_db = history::open(&ph_dir.join("history.sqlite3"), "live-test", "ph-live-test", false).unwrap();
        assert_eq!(history::list_valley_entries(&ph_db, "all", "", 0, 20).unwrap().total, 4);
        let ph_words = words::load_file(&ph_dir, "ph-live-test", false).unwrap();
        assert_eq!(valley_text::dict::Dict::from_words(&ph_words).apply("用一下来福同步").0, "用一下LiveSyncTerm");

        // 3. 手机删掉电脑记录，双方同步后两边均删除且剩余 3 条一致
        {
            let mut db = history::open(&ph_dir.join("history.sqlite3"), "live-test", "ph-live-test", false).unwrap();
            history::delete_entry(&mut db, "v-1798100001000", "live-test", "ph-live-test", true).unwrap();
        }
        sync_http(&ph_dir, &ph_cfg).unwrap();
        let r3 = sync_http(&pc_dir, &pc_cfg).unwrap();
        assert!(r3.history_changed);
        let pc_db = history::open(&pc_dir.join("history.sqlite3"), "live-test", "pc-live-test", false).unwrap();
        assert_eq!(history::list_valley_entries(&pc_db, "all", "", 0, 20).unwrap().total, 3);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn daily_limit_preserves_queue_and_resumes_after_retry_at() {
        let dir = std::env::temp_dir().join(format!("valley-limit-{}", crate::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        words::migrate_if_needed(&dir, "phone").unwrap();
        let mut wf = words::load_file(&dir, "phone", false).unwrap();
        words::save_word(&mut wf, "RetryTest", vec![], WordState::Active, None, "phone").unwrap();
        words::write_atomic(&dir, &wf).unwrap();
        let limited = sync_with_transport(&dir, "owner", "phone", |_| {
            Ok(SyncResponse { retry_secs: Some(3600), ..Default::default() })
        });
        assert!(limited.unwrap_err().contains("额度"));
        let first = read_state(&dir, "owner", "phone").unwrap();
        assert!(first.pending > 0 && first.retry_at > crate::now_ms());
        assert!(sync_with_transport(&dir, "owner", "phone", |_| panic!("提前发送")).is_err());
        let db = history::open(&dir.join("history.sqlite3"), "owner", "phone", false).unwrap();
        set_meta(&db, "retry_at", "1").unwrap();
        drop(db);
        let mut server = FakeServer::default();
        let report = sync_with_transport(&dir, "owner", "phone", |req| Ok(server.handle(req))).unwrap();
        assert_eq!(report.pending, 0);
        assert_eq!(read_state(&dir, "owner", "phone").unwrap().retry_at, 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn dictionary_pages_survive_http_500_and_status_reads_without_requeue() {
        let dir = std::env::temp_dir().join(format!("valley-pages-{}", crate::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut server = FakeServer::default();
        sync_with_transport(&dir, "owner", "phone", |req| Ok(server.handle(req))).unwrap();
        let mut wf = words::load_file(&dir, "phone", false).unwrap();
        for i in 0..269 {
            words::save_word(&mut wf, &format!("BatchTerm{i}"), vec![], WordState::Active, None, "phone").unwrap();
        }
        words::write_atomic(&dir, &wf).unwrap();
        let mut sizes = Vec::new();
        let mut seen = std::collections::HashSet::new();
        let failure = sync_with_transport(&dir, "owner", "phone", |req| {
            sizes.push(req.rows.len());
            if sizes.len() == 2 { return Err("HTTP 500".into()); }
            for row in &req.rows { assert!(seen.insert(row.id.clone())); }
            Ok(server.handle(req))
        });
        assert_eq!(failure.unwrap_err(), "HTTP 500");
        assert_eq!(read_state(&dir, "owner", "phone").unwrap().pending, 169);
        let report = sync_with_transport(&dir, "owner", "phone", |req| {
            sizes.push(req.rows.len());
            for row in &req.rows { assert!(seen.insert(row.id.clone())); }
            Ok(server.handle(req))
        }).unwrap();
        assert_eq!(sizes, [100, 100, 100, 69]);
        assert_eq!(seen.len(), 269);
        assert_eq!(report.pending, 0);
        assert_eq!(read_state(&dir, "owner", "phone").unwrap().pending, 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn reconcile_recovers_missing_outbox_after_words_write_without_looping_remote() {
        let root = std::env::temp_dir().join(format!("valley-reconcile-{}", crate::new_id()));
        let dir = root.join("phone");
        std::fs::create_dir_all(&dir).unwrap();
        words::migrate_if_needed(&dir, "phone1").unwrap();

        // 模拟极简远端：记录所有收到的 push，并下发 1 条远端 pc 词条
        let mut pushed_ids: Vec<String> = Vec::new();
        let mut round = 0usize;
        let run_sync = |pushed_ids: &mut Vec<String>, round: &mut usize| {
            sync_with_transport(&dir, "owner", "phone1", |req| {
                *round += 1;
                let acks: Vec<WireAck> = req
                    .rows
                    .iter()
                    .enumerate()
                    .map(|(i, r)| {
                        if r.tbl == "word" {
                            pushed_ids.push(r.id.clone());
                        }
                        WireAck { index: i, status: "applied".into(), seq: Some((i + 1) as i64), reason: None }
                    })
                    .collect();
                let rows = if *round == 1 {
                    vec![WireRowOut {
                        tbl: "word".into(),
                        id: "remoteterm".into(),
                        data: Some(serde_json::json!({
                            "canonical": "RemoteTerm",
                            "aliases": ["远端词"],
                            "state": "active"
                        })),
                        updated_at: crate::now_ms() + 10_000,
                        device_id: "pc1".into(),
                        deleted: false,
                        seq: 100,
                    }]
                } else {
                    Vec::new()
                };
                Ok(SyncResponse { ok: true, acks, rows, cursor: 100, more: false, retry_secs: None })
            })
        };

        // 第 1 轮：首次同步完成 bootstrap，拉下远端 pc1 的 RemoteTerm
        let r1 = run_sync(&mut pushed_ids, &mut round).unwrap();
        assert!(r1.words_changed && r1.pending == 0);
        pushed_ids.clear();

        // 模拟：本地写 words.json 成功，但 sync_outbox 写入失败（故意不入队）
        let mut wf = words::load_file(&dir, "phone1", false).unwrap();
        words::save_word(&mut wf, "RecoveredTerm", vec!["恢复词".into()], WordState::Active, None, "phone1").unwrap();
        words::write_atomic(&dir, &wf).unwrap();

        // read_state 应自动补录并报告 pending == 1（不会把远端 pc1 的 RemoteTerm 算进来）
        let st = read_state(&dir, "owner", "phone1").unwrap();
        assert_eq!(st.pending, 1, "should detect exactly the 1 missed local word");

        // 第 2 轮同步：自动推送 RecoveredTerm，且绝不回传远端 RemoteTerm
        let r2 = run_sync(&mut pushed_ids, &mut round).unwrap();
        assert_eq!(r2.pending, 0);
        assert_eq!(pushed_ids, vec!["recoveredterm".to_string()]);

        // 第 3 轮同步：无新改动，不再重复推送
        pushed_ids.clear();
        let r3 = run_sync(&mut pushed_ids, &mut round).unwrap();
        assert_eq!(r3.pushed, 0);
        assert!(pushed_ids.is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }
}
