//! 本地规则规范化：确定性的改写，不靠模型。
//! 顺序：口头语 → 口吃式重复（含跨逗号重起句）→ 口述的文件名 → 中文旁边的半角标点。

use std::sync::OnceLock;

use regex::Regex;

mod cjk;
pub(crate) use cjk::{format_mixed, preserves_literals, protected_ranges};

fn re(cell: &'static OnceLock<Regex>, pat: &str) -> &'static Regex {
    cell.get_or_init(|| Regex::new(pat).expect("text regex"))
}

/// 「嗯」「呃」任何位置都去掉，连带它后面的逗号；去完留下的「，。」「开头的逗号」顺手收拾。
fn drop_fillers(s: &str, at_start: bool) -> String {
    static LEAD: OnceLock<Regex> = OnceLock::new();
    static INLINE: OnceLock<Regex> = OnceLock::new();
    static DANGLE: OnceLock<Regex> = OnceLock::new();
    static HEAD: OnceLock<Regex> = OnceLock::new();
    let t = re(&LEAD, r"(^|[，。！？、；：,.!?;:\s])[嗯呃唔]+[，、,\s]*").replace_all(s, "$1");
    let t = re(&INLINE, r"[嗯呃]+").replace_all(&t, "");
    let t = re(&DANGLE, r"[，、,]+([。！？.!?])").replace_all(&t, "$1");
    if at_start {
        re(&HEAD, r"^[，、,。\s]+").replace(&t, "").into_owned()
    } else {
        t.into_owned()
    }
}

fn is_han(c: char) -> bool {
    matches!(c as u32, 0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xF900..=0xFAFF | 0x20000..=0x2FA1F)
}

/// 两个字的重复只在这些字打头时才算口吃（「我很我很」「就是就是」「这个这个」）；
/// 「研究研究」「讨论讨论」「谢谢谢谢」这类正常叠用不动。
const STUTTER_HEAD: &str = "我你他她它这那就是在要很也都还把给跟和对";
/// 单字连说（「在在在」「我我」）只收这些虚字，「哈哈」「看看」「谢谢」不动。
const STUTTER_ONE: &str = "我你他她它在这那就把给跟";

/// 口吃式的重复：
/// - 紧挨着说了两遍的 2..=8 字中文只留一遍，以「一」打头的除外（「一个一个」「一步一步」）；
/// - 隔着一个逗号/顿号/空格紧挨着说了两遍的 3..=8 字重起句（如「明天下午，明天下午」）也收成一遍。
fn drop_stutter(s: &str) -> String {
    let c: Vec<char> = s.chars().collect();
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    'outer: while i < c.len() {
        // 1. 紧挨着重复（2..=8 字）
        for len in (2..=8).rev() {
            if i + 2 * len > c.len() {
                continue;
            }
            let (a, b) = (&c[i..i + len], &c[i + len..i + 2 * len]);
            if a != b || !a.iter().all(|&ch| is_han(ch)) || a[0] == '一' {
                continue;
            }
            if len == 2 && (!STUTTER_HEAD.contains(a[0]) || a == ['是', '是']) {
                continue;
            }
            i += len;
            continue 'outer;
        }
        // 2. 隔一个逗号/顿号/空格的 3..=8 字重起句重复
        for len in (3..=8).rev() {
            if i + 2 * len + 1 > c.len() {
                continue;
            }
            let sep = c[i + len];
            if !matches!(sep, '，' | ',' | '、' | ' ') {
                continue;
            }
            let (a, b) = (&c[i..i + len], &c[i + len + 1..i + 2 * len + 1]);
            if a != b || !a.iter().all(|&ch| is_han(ch)) || a[0] == '一' {
                continue;
            }
            i += len + 1;
            continue 'outer;
        }
        if STUTTER_ONE.contains(c[i]) && c.get(i + 1) == Some(&c[i]) {
            i += 1;
            continue;
        }
        out.push(c[i]);
        i += 1;
    }
    out
}

/// 口述的文件名和网址：「plan点md」「agents 点 md」「github点com」→ plan.md、agents.md、github.com。
/// 只认前面紧挨着英文或数字、后面是常见扩展名的「点」，「一点五」「三点开会」不会碰到。
fn spoken_dots(s: &str) -> String {
    static DOT: OnceLock<Regex> = OnceLock::new();
    re(
        &DOT,
        r"(?i)([A-Za-z0-9_\-]+)\s*点\s*(md|jsonl|json|js|ts|tsx|jsx|py|rs|go|cpp|exe|txt|html|css|toml|yaml|yml|png|jpg|svg|pdf|docx|xlsx|csv|zip|com|cn|io|ai|dev|org|net|app|sh|ps1|bat|dll|lnk)([^A-Za-z0-9]|$)",
    )
    .replace_all(s, "$1.$2$3")
    .into_owned()
}

fn is_cjk(c: char) -> bool {
    matches!(
        c as u32,
        0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xF900..=0xFAFF | 0x3000..=0x303F | 0xFF00..=0xFFEF
    )
}

/// 识别模型在中文里常输出半角标点（「教育,教育」）。紧挨着中文的 , ? ! : ; 改成全角，并去掉它后面多余的空格。
/// 英文和数字之间的不动：「3,000」「v2.1」「Hello, world」原样保留。
pub fn normalize(s: &str) -> String {
    let s = s.trim();
    let ranges = protected_ranges(s);
    if ranges.is_empty() {
        // Keep a standalone "嗯", but never put it back just because an adjacent
        // technical literal split the utterance into multiple slices.
        let cleaned = normalize_prose(s, true);
        return if cleaned.trim().is_empty() { s.to_owned() } else { cleaned };
    }
    let mut out = String::with_capacity(s.len());
    let mut cursor = 0;
    for span in ranges {
        if cursor < span.start {
            out.push_str(&normalize_prose(&s[cursor..span.start], cursor == 0));
        }
        out.push_str(&s[span.clone()]);
        cursor = span.end;
    }
    if cursor < s.len() {
        out.push_str(&normalize_prose(&s[cursor..], false));
    }
    out
}

fn normalize_prose(s: &str, at_start: bool) -> String {
    let collapsed = crate::engine::collapse_asr_loops(s);
    let s = spoken_dots(&drop_stutter(&drop_fillers(&collapsed, at_start)));
    let chars: Vec<char> = s.chars().collect();
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        let prev = out.chars().next_back().or_else(|| (!at_start).then_some('x'));
        let next = matches!(c, ',' | '?' | '!' | ':' | ';')
            .then(|| chars[i + 1..].iter().copied().find(|c| !c.is_whitespace())).flatten();
        let near_cjk =
            prev.is_some_and(is_cjk) || (next.is_some_and(is_cjk) && !prev.is_some_and(|p| p.is_ascii_alphanumeric()));
        let full = match c {
            ',' => Some('，'),
            '?' => Some('？'),
            '!' => Some('！'),
            ':' => Some('：'),
            ';' => Some('；'),
            _ => None,
        };
        match full {
            Some(f) if near_cjk => {
                out.push(f);
                while i + 1 < chars.len() && chars[i + 1] == ' ' {
                    i += 1;
                }
            }
            _ => out.push(c),
        }
        i += 1;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::normalize;

    #[test]
    fn cases() {
        assert_eq!(normalize("所以提到教育,教育大家都很焦虑,这个"), "所以提到教育，教育大家都很焦虑，这个");
        assert_eq!(normalize("门事是什么意思?"), "门事是什么意思？");
        assert_eq!(normalize("大约 3,000 人"), "大约 3,000 人");
        assert_eq!(normalize("版本 v2.1, 下周发"), "版本 v2.1, 下周发");
        assert_eq!(normalize("Hello, world"), "Hello, world");
        assert_eq!(normalize("好的, 我们开始"), "好的，我们开始");
        assert_eq!(normalize("注意: 别删"), "注意：别删");
    }

    #[test]
    fn spoken() {
        assert_eq!(normalize("嗯，稍后会有新的通知"), "稍后会有新的通知");
        assert_eq!(normalize("把那段呃那段文字读完"), "把那段文字读完");
        assert_eq!(normalize("好的，嗯。"), "好的。");
        assert_eq!(normalize("嗯"), "嗯");
        assert_eq!(normalize("  嗯，v2.1.3  "), "v2.1.3");
        assert_eq!(normalize("  早上好, 我们开始  "), "早上好，我们开始");
        assert_eq!(normalize("用 v2.1.3 和 v3.0.0"), "用 v2.1.3 和 v3.0.0");
        assert_eq!(normalize("记得明天记得明天带上伞"), "记得明天带上伞");
        assert_eq!(normalize("今天很想很想出门"), "今天很想出门");
        assert_eq!(normalize("在在在会议开始前"), "在会议开始前");
        assert_eq!(normalize("我们研究研究再说，谢谢谢谢"), "我们研究研究再说，谢谢谢谢");
        assert_eq!(normalize("一个一个来，一步一步走"), "一个一个来，一步一步走");
        assert_eq!(normalize("是是是，看看哈哈"), "是是是，看看哈哈");
        assert_eq!(normalize("打开这个notes点md文件"), "打开这个notes.md文件");
        assert_eq!(normalize("补一个 agents 点 md，打开github点com"), "补一个 agents.md，打开github.com");
        assert_eq!(normalize("一点五倍，三点开会"), "一点五倍，三点开会");
        assert_eq!(normalize("明天下午，明天下午开会"), "明天下午开会");
    }
}

pub fn join_parts(parts: &[String]) -> String {
    let mut result = String::new();
    for part in parts {
        if result.ends_with(|c: char| c.is_ascii_alphanumeric())
            && part.starts_with(|c: char| c.is_ascii_alphanumeric()) {
            result.push(' ');
        }
        result.push_str(part);
    }
    format_mixed(&result)
}
