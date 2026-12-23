//! 云端整理灾难熔断器（`check_deep`）与中英数字等价读法（`spoken_numbers`）。
//! 旧的本地 4B 字面审讯护栏（`check` / `check_with_terms`）2026-12-21 已随 Rethink 彻底删除。

use std::sync::OnceLock;

use regex::Regex;
use unicode_normalization::UnicodeNormalization;

const DIG: [char; 10] = ['零', '一', '二', '三', '四', '五', '六', '七', '八', '九'];

fn int_cn(mut n: u64) -> String {
    if n == 0 {
        return "零".into();
    }
    const UNITS4: [&str; 4] = ["", "万", "亿", "万亿"];
    let mut parts = Vec::new();
    while n > 0 {
        parts.push((n % 10000) as u32);
        n /= 10000;
    }
    if parts.len() > UNITS4.len() {
        return parts.into_iter().rev().map(|p| p.to_string()).collect::<String>();
    }
    let mut out = String::new();
    for i in (0..parts.len()).rev() {
        let p = parts[i];
        if p == 0 {
            if !out.is_empty() && !out.ends_with('零') {
                out.push('零');
            }
            continue;
        }
        let mut seg = String::new();
        let mut zero = false;
        for (j, u) in [(1000u32, "千"), (100, "百"), (10, "十"), (1, "")] {
            let d = (p / j % 10) as usize;
            if d == 0 {
                zero = !seg.is_empty();
            } else {
                if zero {
                    seg.push('零');
                }
                seg.push(DIG[d]);
                seg.push_str(u);
                zero = false;
            }
        }
        if !out.is_empty() && p < 1000 && !out.ends_with('零') {
            out.push('零');
        }
        out.push_str(&seg);
        out.push_str(UNITS4[i]);
    }
    while out.ends_with('零') {
        out.pop();
    }
    if let Some(rest) = out.strip_prefix("一十") {
        format!("十{rest}")
    } else {
        out
    }
}

fn digits_read(s: &str) -> String {
    s.chars().filter_map(|c| c.to_digit(10).map(|d| DIG[d as usize])).collect()
}

/// 将阿拉伯数字、年份与百分比规整为中文读法，供历史对比和相似度计算做数字等价归一。
pub fn spoken_numbers(text: &str) -> String {
    static RE_PCT: OnceLock<Regex> = OnceLock::new();
    static RE_YEAR: OnceLock<Regex> = OnceLock::new();
    static RE_NUM: OnceLock<Regex> = OnceLock::new();
    let re_pct = RE_PCT.get_or_init(|| Regex::new(r"(\d+(?:\.\d+)?)%").unwrap());
    let re_year = RE_YEAR.get_or_init(|| Regex::new(r"(\d{4})年").unwrap());
    let re_num = RE_NUM.get_or_init(|| Regex::new(r"\d+(?:\.\d+)*").unwrap());

    let t: String = text.nfkc().collect();
    let t = re_pct.replace_all(&t, "百分之$1");
    let t = re_year.replace_all(&t, |caps: &regex::Captures| format!("{}年", digits_read(&caps[1])));
    let t = t.replace(',', "");
    re_num
        .replace_all(&t, |caps: &regex::Captures| {
            let mut segs = caps[0].split('.');
            let a = segs.next().unwrap_or("");
            let head = if (a.len() > 1 && a.starts_with('0')) || a.len() > 16 {
                digits_read(a)
            } else {
                match a.parse::<u64>() {
                    Ok(n) => int_cn(n),
                    Err(_) => digits_read(a),
                }
            };
            let mut res = head;
            for b in segs {
                res.push('点');
                res.push_str(&digits_read(b));
            }
            res
        })
        .into_owned()
}

fn has_runaway_loop(polished: &str, source: &str) -> bool {
    let p: Vec<char> = polished.chars().filter(|c| !c.is_whitespace()).collect();
    if p.len() < 40 {
        return false;
    }
    let s: String = source.chars().filter(|c| !c.is_whitespace()).collect();
    for period in 10..=40 {
        if p.len() < period * 4 {
            break;
        }
        for i in 0..=p.len() - period * 4 {
            let pat = &p[i..i + period];
            if &p[i + period..i + period * 2] == pat
                && &p[i + period * 2..i + period * 3] == pat
                && &p[i + period * 3..i + period * 4] == pat
            {
                let needle: String = pat.iter().collect::<String>().repeat(4);
                if !s.contains(&needle) {
                    return true;
                }
            }
        }
    }
    false
}

fn has_multi_item_list(text: &str) -> bool {
    let mut items = 0usize;
    for line in text.lines() {
        let t = line.trim_start();
        let is_num = t.as_bytes().first().is_some_and(|b| b.is_ascii_digit())
            && t.get(1..).is_some_and(|rest| rest.starts_with('.') || rest.starts_with('、') || rest.starts_with(')'));
        let is_bul = t.starts_with("- ") || t.starts_with("• ") || t.starts_with("* ");
        if is_num || is_bul {
            items += 1;
            if items >= 2 {
                return true;
            }
        }
    }
    false
}

fn source_implies_list(source: &str) -> bool {
    ["第一", "第二", "首先", "其次", "另外", "步骤", "1.", "2.", "一是", "二是", "分点", "清单", "列表"]
        .iter()
        .any(|k| source.contains(k))
}

/// 深度润色协议与灾难熔断器（为强推理 API 让路）：
/// 完全信任强模型的语义纠错、数字规范化、英文拼写修复、口语压缩和分段排版；
/// 仅拦截真正故障：空输出/严重截断、短句扩写清单或失控膨胀、越界助手回复、内部标签泄漏/复读循环。
pub fn check_deep(source: &str, raw_content: &str, polished: &str) -> Vec<String> {
    let mut reasons = Vec::new();
    let trimmed = polished.trim();
    if trimmed.is_empty() {
        return vec!["输出为空".into()];
    }
    if source.trim() == trimmed {
        return reasons;
    }

    // 1. 内部提示词标签泄漏
    for tag in ["<input>", "</input>", "<terms>", "</terms>", "<pinyin>", "</pinyin>", "<screen>", "</screen>", "<style>", "</style>", "<long>", "</long>", "<output>", "<think>", "</think>"] {
        if trimmed.contains(tag) {
            reasons.push(format!("泄漏标签 {tag}"));
            break;
        }
    }

    // 2. 越界聊天 / 拒答助手腔（仅在未按协议用 <output> 包裹且原文并非以此开头时拦截）
    if !raw_content.contains("<output>") {
        const CHAT_PREFIXES: &[&str] = &[
            "抱歉，我无法", "抱歉,我无法", "对不起，我无法", "对不起,我无法",
            "作为一个ai", "作为一个人工智能", "我是一个ai", "我是一个人工智能",
            "好的，以下是", "好的,以下是", "以下是整理", "以下是润色", "以下是为您",
            "当然，以下是", "当然,以下是",
        ];
        let low = trimmed.to_lowercase();
        let src_low = source.trim().to_lowercase();
        if CHAT_PREFIXES.iter().any(|p| low.starts_with(p) && !src_low.starts_with(p)) {
            reasons.push("越界助手回复".into());
        }
    }

    // 3. 严重截断 / 短句扩写列表 / 失控膨胀（按有效字数分段保护短中长句）
    let src_n = source.chars().filter(|c| c.is_alphanumeric()).count();
    let out_n = trimmed.chars().filter(|c| c.is_alphanumeric()).count();
    if src_n >= 60 && (out_n as f64) < (src_n as f64) * 0.18 {
        reasons.push(format!("极端截断 {src_n}→{out_n}"));
    } else if (16..60).contains(&src_n) && (out_n < 4 || (out_n as f64) < (src_n as f64) * 0.25) {
        reasons.push(format!("短中句严重截断 {src_n}→{out_n}"));
    } else if (6..16).contains(&src_n) && out_n <= 2 && out_n * 100 < src_n * 30 {
        reasons.push(format!("短句疑被当指令执行或截断 {src_n}→{out_n}"));
    } else if src_n < 28 && !source.contains('\n') && !source_implies_list(source) && has_multi_item_list(trimmed) {
        reasons.push("短句扩写列表".into());
    } else if (4..25).contains(&src_n) && (out_n as f64) > (src_n as f64) * 1.45 + 6.0 {
        reasons.push(format!("短句失控膨胀 {src_n}→{out_n}"));
    } else if src_n >= 25 && (out_n as f64) > (src_n as f64) * 1.55 + 18.0 {
        reasons.push(format!("失控膨胀 {src_n}→{out_n}"));
    }

    // 4. 严重复读循环
    if has_runaway_loop(trimmed, source) {
        reasons.push("输出复读循环".into());
    }

    reasons
}
