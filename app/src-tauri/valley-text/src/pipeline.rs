//! 管线：识别之后、交付之前的文字步骤。正式版（`lib.rs`）、回放测试和 `valley.exe --pipeline` 都调这一份，
//! 评测不再自己仿写。顺序：每段去掉和上一段重叠的开头 → 规范化 → 词典替换；各段拼成忠实成品；
//! 整理模式再带 `<terms>` 和屏幕文字发云端，回来的文字再规范化一次。

use crate::dict::Dict;
use crate::polish::{self, ApiUsage, DeepApi, PolishOutcome, PolishStyle};
use crate::text;

/// 整理时 `<terms>` 最多带几个词典候选。
pub const TERMS_MAX: usize = 15;

/// 一段识别结果处理后的样子。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Segment {
    /// 去掉和上一段重叠的开头之后的识别原文。
    pub raw: String,
    /// 规范化、词典替换后的文字（忠实成品的一段）。
    pub aliased: String,
    /// 这段命中的词典标准写法。
    pub hits: Vec<String>,
}

/// 一段识别原文 → 去掉和上一段重叠的开头 → 规范化 → 词典替换。
/// `prev_raw` 是上一段的完整识别原文；`overlapped` 表示这段开头带着上一段末尾（切段时往前带了重叠）。
pub fn segment(dict: &Dict, prev_raw: &str, raw: &str, overlapped: bool) -> Segment {
    let raw = if overlapped { text::drop_overlap(prev_raw, raw) } else { raw };
    let (aliased, hits) = dict.apply(&text::normalize(raw));
    Segment { raw: raw.to_string(), aliased, hits }
}

/// 云端识别的一段：只去掉和上一段重叠的开头、替换词典词，其余文字原样保留（用户 2027-01-02 定）。
pub fn cloud_segment(dict: &Dict, prev_raw: &str, raw: &str, overlapped: bool) -> Segment {
    let raw = if overlapped { text::drop_overlap(prev_raw, raw) } else { raw }.trim();
    let (aliased, hits) = dict.apply(raw);
    Segment { raw: raw.to_string(), aliased, hits }
}

/// 整段的忠实结果。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Faithful {
    /// 忠实成品（各段拼接）。
    pub text: String,
    /// 非空的各段。
    pub parts: Vec<String>,
    /// 各段命中的词典词，去重、按出现顺序。
    pub hits: Vec<String>,
}

/// 按顺序处理整段口述的各段识别原文。`segments[i].1` 表示第 i 段开头带着上一段末尾。
pub fn faithful(dict: &Dict, segments: &[(String, bool)]) -> Faithful {
    joined(segments, |prev, raw, overlapped| segment(dict, prev, raw, overlapped))
}

/// 同 [`faithful`]，但各段来自云端识别，见 [`cloud_segment`]。
pub fn cloud(dict: &Dict, segments: &[(String, bool)]) -> Faithful {
    joined(segments, |prev, raw, overlapped| cloud_segment(dict, prev, raw, overlapped))
}

fn joined(segments: &[(String, bool)], each: impl Fn(&str, &str, bool) -> Segment) -> Faithful {
    let mut out = Faithful::default();
    let mut prev_raw = "";
    for (raw, overlapped) in segments {
        let seg = each(prev_raw, raw, *overlapped);
        prev_raw = raw;
        for h in seg.hits {
            if !out.hits.contains(&h) {
                out.hits.push(h);
            }
        }
        if !seg.aliased.trim().is_empty() {
            out.parts.push(seg.aliased);
        }
    }
    out.text = text::join_parts(&out.parts);
    out
}

/// 整理时放进 `<terms>` 的词典候选。
pub fn terms(dict: &Dict, faithful: &str) -> Vec<String> {
    dict.candidates_for(faithful, TERMS_MAX)
}

/// 整理：忠实成品带命中词、候选词和屏幕文字发云端；回来的文字只做标点规范化（不再重跑删口癖/去口吃）。
/// 没配接口或调用失败时 `outcome.text` 是忠实成品，`used_fallback` 为真。
pub fn deep(api: &DeepApi, faithful: &str, hits: &[String], candidates: &[String], screen: &str) -> (PolishOutcome, Option<ApiUsage>) {
    deep_styled(api, faithful, hits, candidates, screen, PolishStyle::General)
}

/// 带前台应用场景风格的整理；`PolishStyle::Faithful` 不发云端直接返回忠实成品。
pub fn deep_styled(
    api: &DeepApi,
    faithful: &str,
    hits: &[String],
    candidates: &[String],
    screen: &str,
    style: PolishStyle,
) -> (PolishOutcome, Option<ApiUsage>) {
    let (mut out, usage) = polish::run_deep_styled(api, faithful, hits, candidates, screen, style);
    if style != PolishStyle::Faithful {
        out.text = text::normalize_punct(&out.text);
    }
    (out, usage)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dict::{AliasEntry, LearnedStore};

    #[test]
    fn faithful_drops_overlap_normalizes_and_aliases() {
        let dict = Dict::build(&[AliasEntry { canonical: "VioRelay".into(), aliases: vec!["BioRelay".into()] }], &LearnedStore::default(), &crate::dict::Vocab::builtin());
        let f = faithful(&dict, &[
            ("嗯，我们打开BioRelay看看效果".into(), false),
            ("看看效果怎么样".into(), true),
            ("".into(), false),
        ]);
        assert_eq!(f.parts.len(), 2, "{f:?}");
        assert!(f.text.contains("VioRelay"), "{f:?}");
        assert!(!f.text.contains('嗯'), "{f:?}");
        assert_eq!(f.text.matches("看看效果").count(), 1, "{f:?}");
        assert!(f.text.ends_with("怎么样"), "{f:?}");
        assert_eq!(f.hits, ["VioRelay"]);
        let one = segment(&dict, "", "BioRelay", false);
        assert_eq!((one.raw.as_str(), one.aliased.as_str()), ("BioRelay", "VioRelay"));
        // 云端的字除了词典词，一个都不动。
        let c = cloud(&dict, &[("嗯，我们打开BioRelay看看效果".into(), false), ("看看效果怎么样".into(), true)]);
        assert!(c.text.starts_with('嗯') && c.text.contains("VioRelay"), "{c:?}");
        assert_eq!(c.text.matches("看看效果").count(), 1, "{c:?}");
    }
}
