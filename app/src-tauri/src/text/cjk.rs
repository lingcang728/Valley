//! Adapted from Hex v3.8.1's CJK spacing rules. MIT: docs/licenses/hex-quality.md.
//! No script conversion. Technical spans are copied verbatim, including case.
use super::{is_han, re};
use regex::Regex;
use std::ops::Range;
use std::sync::OnceLock;

fn is_kana(c: char) -> bool {
    matches!(c, '\u{3040}'..='\u{30ff}' | '\u{31f0}'..='\u{31ff}')
}

fn is_wide_punctuation(c: char) -> bool {
    matches!(c,
        '\u{3000}'..='\u{303f}' | '\u{ff01}'..='\u{ff0f}' |
        '\u{ff1a}'..='\u{ff20}' | '\u{ff3b}'..='\u{ff40}' | '\u{ff5b}'..='\u{ff65}')
}

fn full_width(c: char) -> Option<char> {
    Some(match c {
        ',' => '，',
        '?' => '？',
        '!' => '！',
        ';' => '；',
        ':' => '：',
        '.' => '。',
        _ => return None,
    })
}

/// Keep 第3次、2026年、9点 etc. together. Don't eat an existing space in "3 个".
fn bound_number(before: Option<char>, token: &str, after: Option<char>) -> bool {
    token.bytes().all(|b| b.is_ascii_digit())
        && (matches!(before, Some('第' | '初'))
            || after.is_some_and(|c| {
                "年月日号號时時点點分秒天周週岁歲个個次章节節行列页頁条條项項种種位名台臺部件份套批组組层層楼樓栋棟期届屆级級班倍成折元块塊毛角万萬亿億千百十度".contains(c)
            }))
}

/// Ordered, nonoverlapping UTF-8 byte offsets. In particular, do not run filler,
/// repeat, dictionary or punctuation fixes on a literal's interior. Spaces inside
/// paths are unambiguous when quoted; backticks also protect arbitrary code.
pub(crate) fn protected_ranges(text: &str) -> Vec<Range<usize>> {
    static LITERAL: OnceLock<Regex> = OnceLock::new();
    let regex = re(
        &LITERAL,
        r#"(?x)
        \x60[^\x60\r\n]*\x60
        | ["“](?:[A-Za-z]:[\\/]|\\\\|[.~]?/|[A-Za-z][A-Za-z0-9+.-]*://)[^"”\r\n]*["”]
        | (?:[A-Za-z][A-Za-z0-9+.-]*://|[A-Za-z]:[\\/]|\\\\|\.{1,2}[\\/]|~?[\\/]|[A-Za-z0-9_.-]+[\\/])
          (?:[A-Za-z0-9._-]+(?:\x20[A-Za-z0-9._-]+)+\\)*
          \p{Han}*(?:[\\/=&]\p{Han}*|[^\x80-\x{10ffff}\s<>"\x60])*

        | [A-Za-z0-9_+.-]+@[A-Za-z0-9_-]+(?:\.[A-Za-z0-9_-]+)+
        | (?:[A-Za-z0-9_-]+\.)+[A-Za-z0-9_-]+(?:[+:][A-Za-z0-9.-]+|%)?
        | [A-Za-z0-9]+(?:[-_][A-Za-z0-9]+){2,}
        | [A-Za-z]+-[0-9][A-Za-z0-9]*
        | [A-Za-z][A-Za-z0-9_-]*:[0-9][A-Za-z0-9_-]*
        | --[A-Za-z0-9][A-Za-z0-9_.=-]* | \.[A-Za-z][A-Za-z0-9_-]*
    "#,
    );
    regex
        .find_iter(text)
        .map(|m| {
            // A bare path can contain CJK folders. A Han suffix immediately following
            // an ASCII basename ("src/main.rs的") is normally prose, not a folder.
            let token = m.as_str().trim_end_matches([',', '.', ';', ':', '!', '?']);
            let stem = token.trim_end_matches(is_han);
            let end = if stem.ends_with(|c: char| c.is_ascii_alphanumeric()) {
                stem
            } else {
                token
            };
            m.start()..m.start() + end.len()
        })
        .collect()
}

pub(crate) fn preserves_literals(before: &str, after: &str) -> bool {
    if before == after {
        return true;
    }
    let old = protected_ranges(before);
    if old.is_empty() {
        return true;
    }
    let mut remaining = protected_ranges(after).into_iter();
    old.into_iter()
        .all(|token| remaining.any(|next| before[token.clone()] == after[next]))
}

/// Width and spacing only, after dictionary replacement and at polish output.
/// Never fold internal Latin spaces, line breaks or literal contents.
pub(crate) fn format_mixed(text: &str) -> String {
    if !text.chars().any(is_han) || text.chars().any(is_kana) {
        return text.to_owned();
    }
    let mut out = String::with_capacity(text.len() + 8);
    let mut cursor = 0;
    for literal in protected_ranges(text) {
        prose(&mut out, &text[cursor..literal.start]);
        append_token(
            &mut out,
            &text[literal.clone()],
            text[literal.end..].chars().next(),
        );
        cursor = literal.end;
    }
    prose(&mut out, &text[cursor..]);
    out
}

fn append_token(out: &mut String, token: &str, after: Option<char>) {
    let before = out.chars().next_back();
    let bound = bound_number(before, token, after);
    if !bound && before.is_some_and(is_han) {
        out.push(' ');
    }
    out.push_str(token);
    if !bound && after.is_some_and(is_han) {
        out.push(' ');
    }
}

fn prose(out: &mut String, s: &str) {
    static WORD: OnceLock<Regex> = OnceLock::new();
    let words = re(
        &WORD,
        r"(?x)
        [Cc]\+\+[0-9]* | [CcFf]\x23
        | [0-9]+(?:[,:][0-9]+)*%?
        | [@$\x23]?[A-Za-z0-9_]+(?:['-][A-Za-z0-9_]+)*
    ",
    );
    let mut cursor = 0;
    for token in words.find_iter(s) {
        marks(out, &s[cursor..token.start()]);
        append_token(out, token.as_str(), s[token.end()..].chars().next());
        cursor = token.end();
    }
    marks(out, &s[cursor..]);
}

fn marks(out: &mut String, s: &str) {
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        let prev = out.chars().next_back();
        if c == ' ' {
            let next = chars.peek().copied();
            if prev.is_some_and(is_wide_punctuation)
                || next.is_some_and(is_wide_punctuation)
                || (prev.is_some_and(is_han) && next.and_then(full_width).is_some())
            {
                continue;
            }
        }
        if let Some(wide) = full_width(c) {
            let next = chars.clone().find(|&ch| ch != ' ');
            // A single English word can end a Chinese clause. Don't change a
            // longer English clause (e.g. "先看，let's check the trace first.").
            let chinese_tail = matches!(c, '.' | '!' | '?' | ',')
                && prev.is_some_and(|ch| ch.is_ascii_alphanumeric())
                && out
                    .trim_end_matches(|ch: char| {
                        ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-')
                    })
                    .trim_end_matches(' ')
                    .ends_with(is_han);
            if prev.is_some_and(is_han) || next.is_some_and(is_han) || chinese_tail {
                out.push(wide);
                continue;
            }
        }
        out.push(c);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::text::normalize;

    #[test]
    fn spacing_and_marks_are_idempotent() {
        for (raw, expected) in [
            ("用Claude Code跑个test!", "用 Claude Code 跑个 test！"),
            ("帮我把这个PR merge一下", "帮我把这个 PR merge 一下"),
            ("先看PR, 再发版.", "先看 PR，再发版。"),
            (
                "这个bug, let's check the trace first.",
                "这个 bug，let's check the trace first.",
            ),
            ("用C++和C#完成第3次检查", "用 C++ 和 C# 完成第3次检查"),
            ("2026年12月3日降了15%", "2026年12月3日降了 15%"),
            ("大约 3,000 人", "大约 3,000 人"),
            ("看README。\r\n然后改API", "看 README。\r\n然后改 API"),
            (
                "Try  this,  don't change it.",
                "Try  this,  don't change it.",
            ),
            ("今日はGitHubを使う。", "今日はGitHubを使う。"),
        ] {
            assert_eq!(format_mixed(raw), expected);
            assert_eq!(format_mixed(expected), expected);
        }
    }

    #[test]
    fn literals_survive_rules_and_layout_byte_for_byte() {
        for token in [
            "https://example.org/a?q=abcabcabc&k=000000",
            "https://example.org/docs/中文A?p=1#foo",
            "mail+demo@example.org",
            "v2.1.0-rc.2",
            "Qwen/Qwen3.5-4B",
            "Qwen3.5-4B",
            "GPT-4o",
            "llama3:8b",
            "src/main.rs",
            r"C:\项目\工具A\notes.md",
            r"\\server\folder\abcabcabc.txt",
            r"C:\Program Files\Valley\app.exe",
            r#""D:\Some Tools\版本A\tool.exe""#,
            "./build/test.1",
            "/opt/release/v2/bin",
            "--output-format",
            "\x60echo 嗯呃, X\x60",
        ] {
            let raw = format!("打开{token}然后检查");
            let expected = format!("打开 {token} 然后检查");
            let spans = protected_ranges(&raw);
            assert_eq!(spans.len(), 1, "{raw}");
            assert_eq!(&raw[spans[0].clone()], token);
            assert_eq!(format_mixed(&normalize(&raw)), expected);
            assert!(preserves_literals(&raw, &expected));
        }
        assert!(protected_ranges("deepseek-v4 flash和sample_output").is_empty());
    }

    #[test]
    fn polish_must_not_destroy_or_recase_a_technical_identifier() {
        assert!(!preserves_literals("用 Qwen3.5-4B", "用 Qwen3.5-4b"));
        assert!(!preserves_literals("src/a.rs、src/a.rs", "src/a.rs"));
        assert!(!preserves_literals(
            "打开 https://example.org/a",
            "打开 https://example.org/ab"
        ));
        assert!(preserves_literals("用 v1.0 和 v2.0", "使用 v1.0 及 v2.0。"));
    }
}
