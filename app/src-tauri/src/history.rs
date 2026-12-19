//! Zero-audio local dictation history & Agent diagnostic store.
//! Valley stores text + full pipeline diagnostics only; paired audio is read directly from Typeless Recordings/.
#[cfg(test)]
mod tests;
use crate::config;
use crate::typeless::history as typeless;
use rusqlite::{params, Connection, OptionalExtension};
use serde::Serialize;
use std::{path::Path, sync::Mutex, time::Duration};
use tauri::{AppHandle, Emitter, Manager};
use unicode_normalization::UnicodeNormalization;

pub(crate) type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;
static SYNC_ERROR: Mutex<Option<String>> = Mutex::new(None);
static SAVE_ERROR: Mutex<Option<String>> = Mutex::new(None);

/// schema.sql 里的视图用 IF NOT EXISTS，旧库不会自动换新定义：版本号落后就先删掉视图再建。
const PAIRS_VERSION: i64 = 3;

fn open(path: &Path) -> Result<Connection> {
    let db = Connection::open(path)?;
    db.busy_timeout(Duration::from_secs(5))?;
    let version: i64 = db.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    if version < PAIRS_VERSION {
        db.execute_batch("DROP VIEW IF EXISTS pairs;")?;
    }
    db.execute_batch(include_str!("history/schema.sql"))?;
    if version < PAIRS_VERSION {
        db.execute_batch(&format!("PRAGMA user_version={PAIRS_VERSION};"))?;
    }
    let columns: Vec<String> = db
        .prepare("PRAGMA table_info(entries)")?
        .query_map([], |r| r.get::<_, String>(1))?
        .collect::<rusqlite::Result<_>>()?;
    // 同步字段：updated 是修改时间（毫秒），owner / device 是所属人和来源设备。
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
    let (owner, device) = config::identity();
    if !device.is_empty() {
        db.execute("UPDATE entries SET owner=?1, device=?2 WHERE source='valley' AND device=''", [&owner, &device])?;
    }
    Ok(db)
}

fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

fn database() -> Result<Connection> {
    open(&config::dir().join("history.sqlite3"))
}

/// 历史页只读查询共用一个连接：schema 只跑一次，`PRAGMA data_version` 才能判断库有没有被别的连接改过。
/// 写入（保存、Typeless 同步、删除）仍各开各的连接，所以每次写入都会让 data_version 变化。
fn with_reader<T>(f: impl FnOnce(&Connection) -> Result<T>) -> Result<T> {
    static READER: Mutex<Option<Connection>> = Mutex::new(None);
    let mut slot = READER.lock().unwrap();
    if slot.is_none() {
        *slot = Some(database()?);
    }
    let result = f(slot.as_ref().unwrap());
    if result.is_err() {
        *slot = None;
    }
    result
}

pub(super) fn start(app: AppHandle) {
    std::thread::spawn(move || {
        let mut previous = None;
        let mut sweep = std::time::Instant::now();
        loop {
            let cfg = config::get();
            if !cfg.sync_typeless || !crate::typeless::installed() {
                previous = None;
                *SYNC_ERROR.lock().unwrap() = None;
            } else if !crate::win::BUSY.load(std::sync::atomic::Ordering::Relaxed) {
                let now = typeless::stamp();
                let full = previous.is_none() || sweep.elapsed() >= Duration::from_secs(1800);
                if full || previous != Some(now) {
                    let result = sync(full);
                    if result.is_ok() {
                        previous = Some(now);
                        if full {
                            sweep = std::time::Instant::now();
                        }
                    }
                    let error = result.as_ref().err().map(ToString::to_string);
                    let changed = *SYNC_ERROR.lock().unwrap() != error;
                    *SYNC_ERROR.lock().unwrap() = error;
                    if changed || result.is_ok_and(|n| n > 0) {
                        let _ = app.emit("history-changed", ());
                    }
                }
            }
            std::thread::sleep(Duration::from_secs(20));
        }
    });
}

static IMPORT: Mutex<()> = Mutex::new(());

pub fn sync(full: bool) -> Result<usize> {
    let _lock = IMPORT.lock().unwrap();
    typeless::import(&mut database()?, &typeless::root()?, full)
}

pub(super) struct Dictation {
    pub started: i64,
    pub ms: i64,
    pub mode: String,
    pub raw: String,
    pub draft: String,
    pub text: String,
    pub meta_json: String,
}

fn insert(db: &mut Connection, item: Dictation) -> Result<()> {
    if item.ms <= 0 && item.text.trim().is_empty() {
        return Err("记录为空".into());
    }
    let id = format!("v-{}", item.started);
    let (owner, device) = config::identity();
    db.execute(
        "INSERT OR REPLACE INTO entries(id,source,kind,started,ms,raw,draft,body,has_audio,meta_json,updated,owner,device)
        VALUES(?1,'valley',?2,?3,?4,?5,?6,?7,0,?8,?9,?10,?11)",
        params![
            id,
            item.mode,
            item.started,
            item.ms.max(1),
            item.raw,
            item.draft,
            item.text,
            item.meta_json,
            now_ms(),
            owner,
            device
        ],
    )?;
    Ok(())
}

pub(super) fn save(app: AppHandle, item: Dictation) {
    std::thread::spawn(move || {
        let result = database().and_then(|mut db| insert(&mut db, item));
        *SAVE_ERROR.lock().unwrap() = result.err().map(|e| format!("山谷记录保存失败 · {e}"));
        let _ = app.emit("history-changed", ());
    });
}

// ------------------------------------------------------------------ 自动差异归因

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Verdict {
    /// polish_drift | guard_fallback | asr_gap | style_diff | match
    pub tag: &'static str,
    pub label: &'static str,
    pub similarity: f64,
    pub ref_coverage: f64,
    pub issue: bool,
}

fn norm_chars(s: &str) -> Vec<char> {
    crate::polish::guard::spoken_numbers(s)
        .replace('两', "二")
        .nfkc()
        .filter(|c| c.is_alphanumeric())
        .flat_map(|c| c.to_lowercase())
        .collect()
}

fn lcs_len(a: &[char], b: &[char]) -> usize {
    if a.is_empty() || b.is_empty() {
        return 0;
    }
    let (short, long) = if a.len() <= b.len() { (a, b) } else { (b, a) };
    let cap = 600usize;
    let short = &short[..short.len().min(cap)];
    let long = &long[..long.len().min(cap)];
    let mut prev = vec![0usize; short.len() + 1];
    let mut cur = vec![0usize; short.len() + 1];
    for &lc in long {
        for (j, &sc) in short.iter().enumerate() {
            cur[j + 1] = if lc == sc {
                prev[j] + 1
            } else {
                prev[j + 1].max(cur[j])
            };
        }
        std::mem::swap(&mut prev, &mut cur);
        cur.fill(0);
    }
    prev[short.len()]
}

fn sim_and_cov(src: &str, reference: &str) -> (f64, f64) {
    let a = norm_chars(src);
    let b = norm_chars(reference);
    if a.is_empty() && b.is_empty() {
        return (1.0, 1.0);
    }
    if a.is_empty() || b.is_empty() {
        return (0.0, 0.0);
    }
    let lcs = lcs_len(&a, &b) as f64;
    let sim = (2.0 * lcs) / (a.len().min(600) + b.len().min(600)) as f64;
    let cov = lcs / b.len().min(600) as f64;
    (sim, cov)
}

fn meta_guard_fallback_info(meta_json: &str) -> (bool, Option<String>) {
    if meta_json.is_empty() {
        return (false, None);
    }
    let Ok(v) = serde_json::from_str::<serde_json::Value>(meta_json) else {
        return (false, None);
    };
    let has_reasons = v["guard_reasons"]
        .as_array()
        .is_some_and(|a| !a.is_empty());
    let mut chunk_fb = false;
    let mut model_parts = Vec::new();
    if let Some(chunks) = v["polish_chunks"].as_array() {
        for c in chunks {
            if c["used_fallback"].as_bool() == Some(true) {
                chunk_fb = true;
            }
            let part = c["model_out"]
                .as_str()
                .filter(|s| !s.trim().is_empty())
                .or_else(|| c["final_text"].as_str())
                .unwrap_or("");
            if !part.is_empty() {
                model_parts.push(part);
            }
        }
    }
    let model_out = (!model_parts.is_empty()).then(|| model_parts.concat());
    (has_reasons || chunk_fb, model_out)
}

pub(crate) fn classify_pair(
    raw: &str,
    draft: &str,
    body: &str,
    reference: &str,
    meta_json: &str,
) -> Verdict {
    let (sim_body, cov_body) = sim_and_cov(body, reference);
    let base = if !draft.is_empty() { draft } else { raw };
    let (sim_base, cov_base) = sim_and_cov(base, reference);
    let (fallback, model_out) = meta_guard_fallback_info(meta_json);
    let fallback_hurt = fallback
        && model_out
            .as_deref()
            .is_some_and(|m| sim_and_cov(m, reference).0 > sim_body + 0.03);

    let (tag, label, issue) = if !base.is_empty()
        && sim_body < 0.88
        && norm_chars(base) != norm_chars(body)
        && ((sim_body + 0.04 < sim_base) || (sim_body <= sim_base && cov_body + 0.06 < cov_base))
    {
        ("polish_drift", "整理差异", true)
    } else if fallback && (sim_body < 0.88 || fallback_hurt) {
        ("guard_fallback", "护栏退回", true)
    } else if sim_body >= 0.88 || (cov_body >= 0.92 && sim_body >= 0.80) {
        ("match", "基本一致", false)
    } else if cov_body >= 0.80 {
        ("style_diff", "风格差异", false)
    } else {
        ("asr_gap", "识别差异", true)
    };
    Verdict {
        tag,
        label,
        similarity: (sim_body * 100.0).round() / 100.0,
        ref_coverage: (cov_body * 100.0).round() / 100.0,
        issue,
    }
}

// ------------------------------------------------------------------ 查询与摘要

#[derive(Serialize, Clone)]
pub struct Entry {
    id: String,
    source: String,
    kind: String,
    started: i64,
    ms: i64,
    body: String,
    raw: String,
    draft: String,
    meta_json: String,
    other: Option<String>,
    reference: Option<String>,
    other_audio: bool,
    verdict: Option<Verdict>,
}

#[derive(Serialize, Default, Clone)]
pub struct Summary {
    total_pairs: i64,
    analyzed_pairs: i64,
    valley_only: i64,
    typeless_corpus: i64,
    polish_drift: i64,
    guard_fallback: i64,
    asr_gap: i64,
    style_diff: i64,
    matched: i64,
}

#[derive(Serialize)]
pub struct Page {
    items: Vec<Entry>,
    total: i64,
    summary: Summary,
    warning: Option<String>,
}

const PAGE_SIZE: usize = 12;
const SUMMARY_WINDOW: i64 = 200;

fn row_to_entry(r: &rusqlite::Row<'_>) -> rusqlite::Result<Entry> {
    let body: String = r.get(5)?;
    let raw: String = r.get(6)?;
    let draft: String = r.get(7)?;
    let meta_json: String = r.get(8)?;
    let other: Option<String> = r.get(9)?;
    let reference: Option<String> = r.get(10)?;
    let verdict = reference
        .as_deref()
        .map(|ref_text| classify_pair(&raw, &draft, &body, ref_text, &meta_json));
    Ok(Entry {
        id: r.get(0)?,
        source: r.get(1)?,
        kind: r.get(2)?,
        started: r.get(3)?,
        ms: r.get(4)?,
        body,
        raw,
        draft,
        meta_json,
        other,
        reference,
        other_audio: r.get(11)?,
        verdict,
    })
}

/// 统计和「有问题」列表只在库变化后重算一次（对最近 200 对做 LCS，长口述时很贵）。
/// 键要认得出所有写入：`data_version` 只随**别的**连接提交而变，本连接自己的写入看 `total_changes()`；
/// 再带上连接句柄和行数 / 最大 rowid，换了连接（读连接出错重开、测试各自的库）也不会拿到别人的缓存。
fn cached_summary(tx: &Connection) -> Result<(Summary, Vec<String>)> {
    type Key = (usize, i64, i64, i64, i64);
    static CACHE: Mutex<Option<(Key, Summary, Vec<String>)>> = Mutex::new(None);
    let version: i64 = tx.query_row("PRAGMA data_version", [], |r| r.get(0))?;
    let (rows, last, own): (i64, i64, i64) = tx.query_row(
        "SELECT (SELECT count(*) FROM entries), (SELECT coalesce(max(rowid),0) FROM entries), total_changes()",
        [],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )?;
    let key: Key = (unsafe { tx.handle() } as usize, version, own, rows, last);
    if let Some((k, summary, issues)) = CACHE.lock().unwrap().as_ref() {
        if *k == key {
            return Ok((summary.clone(), issues.clone()));
        }
    }
    let (summary, issues) = compute_summary(tx)?;
    *CACHE.lock().unwrap() = Some((key, summary.clone(), issues.clone()));
    Ok((summary, issues))
}

fn compute_summary(tx: &Connection) -> Result<(Summary, Vec<String>)> {
    let total_pairs: i64 = tx.query_row("SELECT count(*) FROM pairs", [], |r| r.get(0))?;
    let valley_only: i64 = tx.query_row(
        "SELECT count(*) FROM entries e LEFT JOIN pairs p ON p.v=e.id WHERE e.source='valley' AND p.v IS NULL",
        [],
        |r| r.get(0),
    )?;
    let typeless_corpus: i64 = tx.query_row(
        "SELECT count(*) FROM entries WHERE source='typeless'",
        [],
        |r| r.get(0),
    )?;
    let mut summary = Summary {
        total_pairs,
        valley_only,
        typeless_corpus,
        ..Default::default()
    };
    let mut issues = Vec::new();
    let mut stmt = tx.prepare(
        "SELECT e.raw, e.draft, e.body, t.body, e.meta_json, e.id
        FROM entries e JOIN pairs p ON p.v=e.id JOIN entries t ON t.id=p.t
        ORDER BY e.started DESC, e.id DESC LIMIT ?1",
    )?;
    let mut rows = stmt.query([SUMMARY_WINDOW])?;
    while let Some(r) = rows.next()? {
        let raw: String = r.get(0)?;
        let draft: String = r.get(1)?;
        let body: String = r.get(2)?;
        let reference: String = r.get(3)?;
        let meta: String = r.get(4)?;
        let v = classify_pair(&raw, &draft, &body, &reference, &meta);
        if v.issue {
            issues.push(r.get(5)?);
        }
        summary.analyzed_pairs += 1;
        match v.tag {
            "polish_drift" => summary.polish_drift += 1,
            "guard_fallback" => summary.guard_fallback += 1,
            "asr_gap" => summary.asr_gap += 1,
            "style_diff" => summary.style_diff += 1,
            _ => summary.matched += 1,
        }
    }
    Ok((summary, issues))
}

fn list(db: &Connection, filter: &str, query: &str, page: u32) -> Result<Page> {
    let clause = match filter {
        "pairs" | "issues" => "t.id IS NOT NULL",
        "valley" => "e.source='valley'",
        "standalone" => "e.source='valley' AND t.id IS NULL",
        "all" => "1",
        "typeless" => "e.source='typeless'",
        _ => return Err("未知的历史分类".into()),
    };
    let from = format!(
        "FROM entries e LEFT JOIN pairs p ON p.v=e.id
        LEFT JOIN entries t ON t.id=p.t WHERE {clause}
        AND (?1='' OR instr(lower(e.body),lower(?1)) OR instr(lower(e.raw),lower(?1))
            OR instr(lower(e.draft),lower(?1)) OR instr(lower(coalesce(t.body,'')),lower(?1)))"
    );
    let tx = db.unchecked_transaction()?;
    let (summary, issue_ids) = cached_summary(&tx)?;
    let (items, total) = if filter == "issues" {
        // 「有问题」直接用缓存里的 id，只读出这一页的行，不再把 200 对重新比一遍。
        let mut stmt = tx.prepare(&format!(
            "SELECT e.id,e.source,e.kind,e.started,e.ms,e.body,e.raw,e.draft,e.meta_json,
            t.id,t.body,coalesce(t.has_audio,0) {from} AND e.id=?2"
        ))?;
        let mut matched = Vec::new();
        for id in &issue_ids {
            if let Some(entry) = stmt.query_row(params![query, id], row_to_entry).optional()? {
                matched.push(entry);
            }
        }
        let total = matched.len() as i64;
        let start = (page as usize) * PAGE_SIZE;
        let slice = matched.into_iter().skip(start).take(PAGE_SIZE).collect();
        (slice, total)
    } else {
        let total: i64 = tx.query_row(&format!("SELECT count(*) {from}"), [query], |r| r.get(0))?;
        let items = tx
            .prepare(&format!(
                "SELECT e.id,e.source,e.kind,e.started,e.ms,e.body,e.raw,e.draft,e.meta_json,
                t.id,t.body,coalesce(t.has_audio,e.has_audio,0) {from}
                ORDER BY e.started DESC,e.id DESC LIMIT ?2 OFFSET ?3"
            ))?
            .query_map(
                params![query, PAGE_SIZE as i64, page as i64 * PAGE_SIZE as i64],
                row_to_entry,
            )?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        (items, total)
    };
    tx.commit()?;
    let warning = SAVE_ERROR
        .lock()
        .unwrap()
        .clone()
        .or_else(|| SYNC_ERROR.lock().unwrap().clone());
    Ok(Page {
        items,
        total,
        summary,
        warning,
    })
}

fn agent_brief(db: &Connection, limit: usize) -> Result<String> {
    let tx = db.unchecked_transaction()?;
    let (summary, _) = cached_summary(&tx)?;
    let rows: Vec<Entry> = tx
        .prepare(
            "SELECT e.id,e.source,e.kind,e.started,e.ms,e.body,e.raw,e.draft,e.meta_json,
            t.id,t.body,coalesce(t.has_audio,0)
            FROM entries e JOIN pairs p ON p.v=e.id JOIN entries t ON t.id=p.t
            ORDER BY e.started DESC,e.id DESC LIMIT ?1",
        )?
        .query_map([limit as i64], row_to_entry)?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    tx.commit()?;

    let mut md = String::new();
    md.push_str("# 山谷 Valley · 双录诊断摘要\n\n");
    md.push_str(&format!(
        "- 统计（近 {} / 共 {} 对双录；已导入 Typeless 记录 {} 条；山谷独立 {} 条）：\n",
        summary.analyzed_pairs, summary.total_pairs, summary.typeless_corpus, summary.valley_only
    ));
    md.push_str(&format!(
        "  - 整理差异：{} | 护栏退回：{} | 识别差异：{} | 仅风格差异：{} | 基本一致：{}\n\n",
        summary.polish_drift,
        summary.guard_fallback,
        summary.asr_gap,
        summary.style_diff,
        summary.matched
    ));

    let mut ranked: Vec<&Entry> = rows.iter().collect();
    ranked.sort_by_key(|e| match e.verdict.as_ref().map(|v| v.tag) {
        Some("polish_drift") => 0,
        Some("guard_fallback") => 1,
        Some("asr_gap") => 2,
        Some("style_diff") => 3,
        _ => 4,
    });

    for e in ranked {
        let Some(v) = e.verdict.as_ref() else { continue };
        if !v.issue && rows.len() > 8 {
            continue;
        }
        md.push_str(&format!(
            "## [{}] {} · {:.1}s（相似 {:.0}% / 覆盖 {:.0}%）\n",
            v.label,
            e.id,
            e.ms as f64 / 1000.0,
            v.similarity * 100.0,
            v.ref_coverage * 100.0
        ));
        if let Ok(meta) = serde_json::from_str::<serde_json::Value>(&e.meta_json) {
            let rev = meta["app_rev"].as_str().unwrap_or("-");
            let pver = meta["prompt_ver"].as_str().unwrap_or("-");
            let app = meta["focus_app"].as_str().unwrap_or("-");
            let gain = meta["gain_db"].as_f64().unwrap_or(0.0);
            md.push_str(&format!(
                "- 现场：rev=`{rev}` prompt=`{pver}` mode=`{}` app=`{app}` gain=`{gain:.1}dB`\n",
                e.kind
            ));
            if let Some(st) = meta["screen_terms"].as_array().filter(|a| !a.is_empty()) {
                let s: Vec<&str> = st.iter().filter_map(|x| x.as_str()).collect();
                md.push_str(&format!("- 注入屏幕词：{}\n", s.join("、")));
            }
            if let Some(tc) = meta["terms_candidates"].as_array().filter(|a| !a.is_empty()) {
                let s: Vec<&str> = tc.iter().filter_map(|x| x.as_str()).collect();
                md.push_str(&format!("- 音近术语候选：{}\n", s.join(", ")));
            }
            if let Some(gr) = meta["guard_reasons"].as_array().filter(|a| !a.is_empty()) {
                let s: Vec<&str> = gr.iter().filter_map(|x| x.as_str()).collect();
                md.push_str(&format!("- 护栏拦截：{}\n", s.join("；")));
            }
        }
        if !e.raw.is_empty() {
            md.push_str(&format!("- 原始识别：{}\n", e.raw));
        }
        if !e.draft.is_empty() && e.draft != e.raw {
            md.push_str(&format!("- 词典稿：{}\n", e.draft));
        }
        md.push_str(&format!("- 山谷终稿：{}\n", e.body));
        if let Some(ref_text) = e.reference.as_deref() {
            md.push_str(&format!("- Typeless 参考：{ref_text}\n"));
        }
        md.push('\n');
    }
    Ok(md)
}

/// 洞察页的按天汇总（本地日期）。花费只来自山谷自己记下的 deep_usage。
#[derive(Debug, Serialize, PartialEq)]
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

fn insights(db: &Connection) -> Result<Vec<DayStat>> {
    let mut stmt = db.prepare(
        "WITH x AS (
           SELECT source, date(started/1000,'unixepoch','localtime') AS d, length(body) AS n, ms,
                  json_extract(CASE WHEN source='valley' AND json_valid(meta_json) THEN meta_json END,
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

#[tauri::command]
pub async fn history_insights() -> std::result::Result<Vec<DayStat>, String> {
    work(|| with_reader(insights)).await
}

async fn work<T: Send + 'static>(
    f: impl FnOnce() -> Result<T> + Send + 'static,
) -> std::result::Result<T, String> {
    tauri::async_runtime::spawn_blocking(move || f().map_err(|e| e.to_string()))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn history_page(
    filter: String,
    query: String,
    page: u32,
) -> std::result::Result<Page, String> {
    work(move || with_reader(|db| list(db, &filter, query.trim(), page))).await
}

#[tauri::command]
pub async fn history_agent_brief(limit: Option<usize>) -> std::result::Result<String, String> {
    let n = limit.unwrap_or(30).clamp(1, 100);
    work(move || with_reader(|db| agent_brief(db, n))).await
}

#[tauri::command]
pub async fn history_sync() -> std::result::Result<usize, String> {
    work(|| {
        if !crate::typeless::installed() { return Err("未找到本机 Typeless 历史".into()); }
        // 后台正在全量同步时不排队干等，它做完会自己刷新历史页。
        let _lock = IMPORT.try_lock().map_err(|_| "正在同步 Typeless，请稍后查看")?;
        let n = typeless::import(&mut database()?, &typeless::root()?, true)?;
        *SYNC_ERROR.lock().unwrap() = None;
        Ok(n)
    })
    .await
}

fn audio_bytes(id: &str) -> Result<Vec<u8>> {
    if typeless::is_uuid(id) {
        if let Ok(data) = typeless::read_recording(id) {
            return Ok(data);
        }
    }
    Err("找不到原音文件（仅配对的 Typeless 记录支持播放原音）".into())
}

#[tauri::command]
pub async fn history_audio(id: String) -> std::result::Result<tauri::ipc::Response, String> {
    work(move || Ok(tauri::ipc::Response::new(audio_bytes(&id)?))).await
}

#[tauri::command]
pub async fn history_download(app: AppHandle, id: String) -> std::result::Result<String, String> {
    work(move || {
        use std::io::Write;
        let db = database()?;
        let (source, started): (String, i64) = db.query_row(
            "SELECT source,started FROM entries WHERE id=?1",
            [&id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        let (prefix, ext) = if source == "valley" {
            ("Valley", "wav")
        } else {
            ("Typeless", "ogg")
        };
        let data = audio_bytes(&id)?;
        let path = app
            .path()
            .download_dir()?
            .join(format!("{prefix}-{started}.{ext}"));
        let mut file = std::fs::File::create_new(&path).map_err(|e| {
            if e.kind() == std::io::ErrorKind::AlreadyExists {
                "下载目录里已有同名文件".to_string()
            } else {
                e.to_string()
            }
        })?;
        if let Err(e) = file.write_all(&data).and_then(|_| file.sync_all()) {
            drop(file);
            let _ = std::fs::remove_file(&path);
            return Err(e.into());
        }
        Ok(path.display().to_string())
    })
    .await
}

fn remove(db: &mut Connection, id: &str) -> Result<()> {
    let (owner, device) = config::identity();
    let tx = db.transaction()?;
    tx.execute(
        "INSERT OR IGNORE INTO omitted SELECT id FROM entries WHERE id=?1 AND source='typeless'",
        [id],
    )?;
    tx.execute(
        "INSERT OR REPLACE INTO tombstones SELECT id,?2,?3,?4 FROM entries WHERE id=?1 AND source='valley'",
        params![id, now_ms(), owner, device],
    )?;
    tx.execute("DELETE FROM entries WHERE id=?1", [id])?;
    tx.commit()?;
    Ok(())
}

#[tauri::command]
pub async fn history_delete(id: String) -> std::result::Result<(), String> {
    work(move || remove(&mut database()?, &id)).await
}
