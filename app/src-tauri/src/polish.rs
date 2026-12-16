//! 整理：实现都在 `valley_text::polish`（提示词、请求、解析、计价）和 `valley_text::guard`（护栏），
//! 这里只把设置里的接口配置接上，外加 `valley.exe --guard` 的命令行入口。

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
    let api = DeepApi { base: cfg.api_base.clone(), key: cfg.api_key.clone(), model: cfg.api_model.clone() };
    valley_text::polish::run_deep(&api, text, dict_hits, candidate_terms, screen)
}

/// 评测用（`valley.exe --guard`）：每行读 `{"src","out","dict","allowed"}`，
/// 每行写 `{"reasons":[…],"final":"…"}`，`final` 就是生产里这一块最终交付的文字。
/// Python 评测直接用它，不再维护一份会过期的护栏镜像。
pub fn guard_stdin() {
    use std::io::{BufRead, Write};
    let mut out = std::io::stdout().lock();
    for line in std::io::stdin().lock().lines() {
        let Ok(line) = line else { break };
        let v: serde_json::Value = serde_json::from_str(&line).unwrap_or_default();
        let text = |k: &str| v[k].as_str().unwrap_or("").to_string();
        let list = |k: &str| -> Vec<String> {
            v[k].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default()
        };
        let (src, polished) = (text("src"), text("out"));
        let reasons = guard::check_with_terms(&src, &polished, &list("dict"), &list("allowed"));
        let final_text = if reasons.is_empty() {
            polished
        } else {
            project_punctuation(&src, &polished).unwrap_or(src)
        };
        let _ = writeln!(out, "{}", json!({"reasons": reasons, "final": final_text}));
        let _ = out.flush();
    }
}

