//! 跨端共享局域网直连同步核心（序列化行与 LWW 合并规则）：
//! - 四张逻辑表：`history` / `word` / `context` / `suggestion`；
//! - 冲突解决：LWW（`updated` 晚的赢，相同比 `device` 字典序）；
//! - 删除留墓碑、正文清空；不同步 Typeless 历史、音频、API Key 与设置。

use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use valley_text::dict::{SyncContextGroup, SyncSuggestion, WordEntry, WordState, WordsFile};

use crate::words;
pub mod lan;

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct SyncReport {
    pub pulled: usize,
    pub words_changed: bool,
    pub history_changed: bool,
    pub pending: i64,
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
    #[serde(default)]
    pub seq: i64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct WirePayload {
    pub data: Option<serde_json::Value>,
    pub updated_at: i64,
    pub deleted: bool,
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

pub(crate) fn build_history_wire(
    db: &Connection,
    id: &str,
    fallback_ts: i64,
) -> Result<Option<WirePayload>, String> {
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
        return Ok(Some(WirePayload {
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
        return Ok(Some(WirePayload {
            data: None,
            updated_at: updated.max(fallback_ts).max(1),
            deleted: true,
        }));
    }
    Ok(None)
}

pub(crate) fn build_word_wire(file: &WordsFile, id: &str, fallback_ts: i64) -> Option<WirePayload> {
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
    Some(WirePayload {
        data,
        updated_at: w.updated.max(fallback_ts).max(1),
        deleted: w.deleted,
    })
}

pub(crate) fn build_context_wire(file: &WordsFile, id: &str, fallback_ts: i64) -> Option<WirePayload> {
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
    Some(WirePayload {
        data,
        updated_at: c.updated.max(fallback_ts).max(1),
        deleted: c.deleted,
    })
}

pub(crate) fn build_suggestion_wire(
    file: &WordsFile,
    id: &str,
    fallback_ts: i64,
) -> Option<WirePayload> {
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
    Some(WirePayload {
        data,
        updated_at: s.updated.max(fallback_ts).max(1),
        deleted: s.deleted,
    })
}

fn remote_wins(remote_ts: i64, remote_dev: &str, local_ts: i64, local_dev: &str) -> bool {
    (remote_ts, remote_dev) > (local_ts, local_dev)
}

pub(crate) fn apply_remote_history(
    tx: &Connection,
    row: &WireRowOut,
    default_owner: &str,
) -> Result<bool, String> {
    let local_live: Option<(i64, String)> = tx
        .query_row("SELECT updated, device FROM entries WHERE id=?1", [&row.id], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })
        .optional()
        .map_err(|e| format!("查本地历史失败：{e}"))?;
    let local_tomb: Option<(i64, String)> = tx
        .query_row("SELECT updated, device FROM tombstones WHERE id=?1", [&row.id], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })
        .optional()
        .map_err(|e| format!("查本地墓碑失败：{e}"))?;

    let (local_ts, local_dev) = match (local_live, local_tomb) {
        (Some(a), Some(b)) => {
            if (a.0, a.1.as_str()) >= (b.0, b.1.as_str()) {
                a
            } else {
                b
            }
        }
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
    let owner = if p.owner.is_empty() {
        default_owner
    } else {
        p.owner.as_str()
    };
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

pub(crate) fn apply_remote_word(file: &mut WordsFile, row: &WireRowOut) -> bool {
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
    let Some(data) = row.data.clone() else {
        return false;
    };
    let Ok(p) = serde_json::from_value::<WordPayload>(data) else {
        return false;
    };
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

pub(crate) fn apply_remote_context(file: &mut WordsFile, row: &WireRowOut) -> bool {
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
    let Some(data) = row.data.clone() else {
        return false;
    };
    let Ok(p) = serde_json::from_value::<ContextPayload>(data) else {
        return false;
    };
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

pub(crate) fn apply_remote_suggestion(file: &mut WordsFile, row: &WireRowOut) -> bool {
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
    let Some(data) = row.data.clone() else {
        return false;
    };
    let Ok(p) = serde_json::from_value::<SuggestionPayload>(data) else {
        return false;
    };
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
