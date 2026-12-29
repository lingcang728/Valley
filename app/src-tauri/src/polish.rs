//! 整理：实现都在 `valley_text::polish`（提示词、请求、解析、计价）和 `valley_text::guard`（灾难熔断护栏），
//! 这里只把设置里的接口配置接上，外加 `valley.exe --pipeline` 的命令行入口。

use serde_json::json;

pub use valley_text::guard;
pub use valley_text::polish::*;

/// 深度润色（OpenAI 兼容 API），接口取自设置。第二个返回值是这次请求的用量（请求没发出去或没返回就是 None）。
pub fn run_deep(
    cfg: &crate::config::Config,
    text: &str,
    dict_hits: &[String],
    candidate_terms: &[String],
    screen: &str,
) -> (PolishOutcome, Option<ApiUsage>) {
    valley_text::polish::run_deep(&cfg.deep_api(), text, dict_hits, candidate_terms, screen)
}

/// 评测和调试用（`valley.exe --pipeline [数据目录]`）：走和正式版同一份文字管线（`valley_text::pipeline`）。
/// 数据目录缺省是 `%APPDATA%\local.valley.voice`，词典、学到的词和整理接口都从那里读。
/// 每行读 `{"segments":[["识别原文", 是否带上一段重叠], …]}`（或只给 `"text"`，当一段），可选 `"mode":"deep"`、`"screen"`；
/// 每行写 `{"faithful","hits","terms","prompt_ver"}`，整理模式再加 `"deep","used_fallback","note","loose","usage"`。
/// key 只在本进程里用，不打印。
pub fn pipeline_stdin(dir: std::path::PathBuf) {
    use std::io::{BufRead, Write};
    use valley_text::pipeline;
    crate::config::init(dir.clone());
    let api = crate::config::get().deep_api();
    let mut out = std::io::stdout().lock();
    let dict = match valley_text::dict::Dict::load(&dir) {
        Ok(d) => d,
        Err(e) => {
            let _ = writeln!(out, "{}", json!({"error": e}));
            return;
        }
    };
    for line in std::io::stdin().lock().lines() {
        let Ok(line) = line else { break };
        let v: serde_json::Value = serde_json::from_str(&line).unwrap_or_default();
        let segments: Vec<(String, bool)> = match v["segments"].as_array() {
            Some(a) => a.iter().map(|s| (s[0].as_str().unwrap_or("").to_string(), s[1].as_bool().unwrap_or(false))).collect(),
            None => vec![(v["text"].as_str().unwrap_or("").to_string(), false)],
        };
        let f = pipeline::faithful(&dict, &segments);
        let terms = pipeline::terms(&dict, &f.text);
        let deep = v["mode"].as_str() == Some("deep");
        let mut r = json!({
            "faithful": f.text, "hits": f.hits, "terms": terms,
            "prompt_ver": if deep { DEEP_PROMPT_VER } else { "faithful-v1" },
        });
        if let Some(expansion) = dict.snippet(&segments.iter().map(|s|s.0.as_str()).collect::<String>()) {
            r["snippet"]=json!(expansion);
        } else if deep && !f.text.trim().is_empty() {
            let candidates = if api.ready() { terms.clone() } else { Vec::new() };
            let (o, usage) = pipeline::deep(&api, &f.text, &f.hits, &candidates, v["screen"].as_str().unwrap_or(""));
            r["deep"] = json!(o.text);
            r["used_fallback"] = json!(o.used_fallback);
            r["note"] = json!(o.note);
            r["loose"] = json!(o.guard_reasons);
            r["usage"] = serde_json::to_value(usage).unwrap_or_default();
        }
        let _ = writeln!(out, "{r}");
        let _ = out.flush();
    }
}
