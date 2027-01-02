//! 剪贴板历史给 Kotlin 的入口：一个操作名加一段 JSON，回一段 JSON。
use std::path::Path;

use serde_json::{json, Value};
use valley_store::clips::{Clip, Clips, Delta, Manifest};

/// 电脑刚复制的，多久以内才直接放进手机剪贴板。
const FRESH_MS: i64 = 10 * 60 * 1000;

fn cut(mut c: Clip, n: usize) -> Clip {
    if let Some((at, _)) = c.body.char_indices().nth(n) {
        c.body.truncate(at);
    }
    c
}

pub fn run(dir: &Path, me: &str, op: &str, arg: &str) -> Result<Value, String> {
    let a: Value = serde_json::from_str(arg).map_err(|e| e.to_string())?;
    let s = Clips::open(dir, me)?;
    let text = |k: &str| a[k].as_str().unwrap_or_default();
    let id = text("id");
    Ok(match op {
        "text" => json!({ "clip": s.add_text(text("body"))?.map(|c| cut(c, 300)) }),
        "image" => {
            let data = std::fs::read(text("path")).map_err(|e| e.to_string())?;
            let side = |k: &str| a[k].as_u64().unwrap_or(0) as u32;
            json!({ "clip": s.add_image(&data, text("mime"), side("w"), side("h"))? })
        }
        "list" => {
            let n = a["cut"].as_u64().unwrap_or(300) as usize;
            let got = if a["newest"] == true { s.latest()?.into_iter().collect() } else { s.list(text("query"), 0, a["limit"].as_u64().unwrap_or(100) as usize)? };
            json!({ "clips": got.into_iter().map(|c| cut(c, n)).collect::<Vec<_>>() })
        }
        "get" => json!({ "clip": s.get(id)?.filter(|c| !c.gone) }),
        "pin" => {
            s.pin(id, a["on"] == true)?;
            json!({})
        }
        "delete" => {
            s.delete(id)?;
            json!({})
        }
        "clear" => json!({ "cleared": s.clear()? }),
        "offer" => serde_json::to_value(s.offer(&serde_json::from_value::<Manifest>(a).map_err(|e| e.to_string())?)?).map_err(|e| e.to_string())?,
        "finish" => {
            let changed = s.merge(serde_json::from_value::<Delta>(a).map_err(|e| e.to_string())?)?;
            let fresh = s.latest()?.filter(|l| l.device != me && valley_store::now_ms() - l.at < FRESH_MS && changed.iter().any(|c| c.id == l.id));
            json!({ "changed": changed.len(), "fresh": fresh })
        }
        _ => return Err("没有这个操作".into()),
    })
}
