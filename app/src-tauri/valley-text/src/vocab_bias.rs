//! 识别词表偏置（Top-30）与静音回声护栏。桌面、安卓与评测共用。
//!
//! 参考 Voxt 2.0：只给支持 vocabulary 的模型（如 Qwen3-ASR）传最近常用的少量专名，
//! 只传 canonical、绝不传 aliases；当输出末尾分句完全由词表词拼接而成时，判定为
//! 静音片段背诵词表的幻觉回声，需要以空词表重验并裁掉。

use crate::dict::{WordEntry, WordState};

/// 常见日常词不进词表偏置，避免把普通词硬塞进模型输出。
const EVERYDAY_WORDS: &[&str] = &[
    "然后", "这个", "那个", "就是", "可以", "没有", "什么", "怎么", "因为", "所以",
    "现在", "今天", "明天", "昨天", "时候", "自己", "知道", "觉得", "一个", "一下",
    "我们", "你们", "他们", "大家", "还是", "但是", "如果", "已经", "需要", "可能",
];

fn is_tech_or_distinct(term: &str) -> bool {
    let chars: Vec<char> = term.chars().collect();
    if chars.len() < 2 {
        return false;
    }
    if EVERYDAY_WORDS.contains(&term) {
        return false;
    }
    let ascii_alnum = chars.iter().filter(|c| c.is_ascii_alphanumeric()).count();
    let has_letter = chars.iter().any(|c| c.is_ascii_alphabetic());
    let all_digits = chars.iter().all(|c| c.is_ascii_digit());
    if all_digits {
        return false;
    }
    // 英文/混合技术专名优先；纯中文要求至少 2 字且不是日常词。
    has_letter || ascii_alnum > 0 || chars.iter().filter(|c| !c.is_whitespace()).count() >= 2
}

/// 从 words.json 的条目里按优先度选出最多 `limit` 个启用中的专名（只取 canonical）。
/// 排序：英文技术词优先，其次按 updated 降序、长度降序；去重（忽略大小写）。
pub fn top_terms(words: &[WordEntry], limit: usize) -> Vec<String> {
    let mut entries: Vec<&WordEntry> = words
        .iter()
        .filter(|w| !w.deleted && w.state == WordState::Active)
        .filter(|w| is_tech_or_distinct(w.canonical.trim()))
        .collect();
    entries.sort_by(|a, b| {
        let ascii = |t: &str| if t.chars().any(|c| c.is_ascii_alphabetic()) { 0 } else { 1 };
        // 先按有无英文字母分组，再按 updated 降序、字数降序
        ascii(a.canonical.trim())
            .cmp(&ascii(b.canonical.trim()))
            .then_with(|| b.updated.cmp(&a.updated))
            .then_with(|| b.canonical.trim().chars().count().cmp(&a.canonical.trim().chars().count()))
    });
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    for w in entries {
        let term = w.canonical.trim();
        let key = term.to_lowercase();
        if term.is_empty() || !seen.insert(key) {
            continue;
        }
        out.push(term.to_string());
        if out.len() >= limit {
            break;
        }
    }
    out
}

fn normalize(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_alphanumeric())
        .filter(|c| !matches!(c, '嗯' | '呃' | '啊'))
        .flat_map(|c| c.to_lowercase())
        .collect()
}

fn composed_of_terms(text: &str, terms: &[String]) -> bool {
    if text.is_empty() {
        return false;
    }
    let terms: Vec<String> = terms.iter().map(|t| normalize(t)).filter(|t| !t.is_empty()).collect();
    if terms.is_empty() {
        return false;
    }
    let chars: Vec<char> = text.chars().collect();
    let mut reachable = vec![false; chars.len() + 1];
    reachable[0] = true;
    for i in 0..chars.len() {
        if !reachable[i] {
            continue;
        }
        for term in &terms {
            let tc: Vec<char> = term.chars().collect();
            if i + tc.len() <= chars.len() && chars[i..i + tc.len()] == tc[..] {
                reachable[i + tc.len()] = true;
            }
        }
    }
    reachable[chars.len()]
}

/// 检查识别输出的最后一个分句（去掉标点、空格、语气词后）是否完全由本次传入的
/// 词表词拼接而成。命中即视为静音段背诵词表的幻觉回声，需要用空词表重验。
pub fn is_vocabulary_echo(output: &str, vocab: &[String]) -> bool {
    if vocab.is_empty() {
        return false;
    }
    let last = output
        .split(|c| matches!(c, '。' | '！' | '？' | '!' | '?' | '；' | ';' | '\n'))
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .last()
        .unwrap_or("");
    let norm = normalize(last);
    if norm.is_empty() {
        return false;
    }
    composed_of_terms(&norm, vocab)
}

/// 无偏置重验结果是否仍包含任一被拦截的词表词。
pub fn contains_any_term(text: &str, vocab: &[String]) -> bool {
    let norm = normalize(text);
    if norm.is_empty() {
        return false;
    }
    vocab.iter().any(|t| {
        let nt = normalize(t);
        !nt.is_empty() && norm.contains(&nt)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn word(canonical: &str, updated: i64) -> WordEntry {
        WordEntry {
            id: canonical.to_string(),
            canonical: canonical.to_string(),
            aliases: vec![],
            state: WordState::Active,
            updated,
            deleted: false,
            device: String::new(),
        }
    }

    #[test]
    fn picks_english_terms_first_and_skips_everyday_or_disabled() {
        let mut ignored = word("Foo", 100);
        ignored.state = WordState::Ignored;
        let mut deleted = word("Bar", 101);
        deleted.deleted = true;
        let words = vec![
            word("然后", 999),
            word("泽普桥", 50),
            word("Qwen", 10),
            word("SGLang", 5),
            ignored,
            deleted,
            word("A", 200),
        ];
        assert_eq!(top_terms(&words, 30), vec!["Qwen", "SGLang", "泽普桥"]);
        assert_eq!(top_terms(&words, 2), vec!["Qwen", "SGLang"]);
    }

    #[test]
    fn detects_trailing_vocab_echo_and_keeps_real_speech() {
        let vocab = vec!["Voxt".to_string(), "Omni".to_string(), "SGLang".to_string()];
        assert!(is_vocabulary_echo("我今天测试了一下。嗯。Voxt，Omni，SGLang。", &vocab));
        assert!(is_vocabulary_echo("Voxt Omni", &vocab));
        assert!(!is_vocabulary_echo("我们用 Voxt 做识别", &vocab));
        assert!(!is_vocabulary_echo("今天天气不错。", &vocab));
        assert!(!is_vocabulary_echo("嗯。啊。", &vocab));
    }

    #[test]
    fn unbiased_rerun_keeps_only_clean_text() {
        let vocab = vec!["Voxt".to_string(), "SGLang".to_string()];
        assert!(contains_any_term("我们用 SGLang", &vocab));
        assert!(!contains_any_term("好的", &vocab));
    }
}
