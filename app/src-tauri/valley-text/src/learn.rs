//! 跨端共享的手动改词自动学词纯计算层（桌面端与安卓端共用同一套差分提取、防脏词护栏与稳定等待逻辑）：
//! - 不依赖窗口句柄、UIA、Tauri、JNI 或全局状态；
//! - 只分析内存里的字符串，不写盘、不打日志；
//! - 明确的词条更正返回 `auto = true`（立即入词典并给原位撤销），拿不准或高误杀风险返回 `auto = false`（默默记着，第二次才生效），虚词/纯增删/数字/接着往下写直接过滤。

use std::time::Duration;

use serde::{Deserialize, Serialize};

pub fn norm_nl(s: &str) -> String {
    s.replace("\r\n", "\n").replace('\r', "\n")
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Edit {
    pub wrong: String,
    pub right: String,
    pub auto: bool,
}

/// 跟踪输入法组字状态，屏蔽正在打拼音 / 选候选词时的中间抖动（主要供桌面 UIA 使用）。
pub struct ImeWatch {
    last: String,
    live: bool,
}

impl ImeWatch {
    pub fn new(current: String) -> Self {
        Self { last: current, live: false }
    }

    pub fn update(&mut self, now: String, text_event: bool) -> bool {
        self.live = if now.is_empty() {
            false
        } else if now == self.last {
            self.live && !text_event
        } else if !text_event {
            true
        } else {
            now.chars().all(|c| c.is_ascii_alphabetic() || c == '\'' || c == ' ')
        };
        self.last = now;
        self.live
    }
}

/// 改动防抖器：内容停止变化满 900 ms 才触发一次提取，防止删一半或刚改前半截时误学。
#[derive(Default)]
pub struct PendingEdit {
    pub text: String,
    since: Duration,
    pub waiting: bool,
}

impl PendingEdit {
    pub fn clear(&mut self) {
        self.text.clear();
        self.waiting = false;
    }

    pub fn observe(&mut self, text: String, now: Duration) -> bool {
        if self.text != text {
            self.text = text;
            self.since = now;
            self.waiting = true;
        }
        if self.waiting && now.saturating_sub(self.since) >= Duration::from_millis(900) {
            self.waiting = false;
            return true;
        }
        false
    }
}

pub fn matches_frame(s: &str, a: &str, b: &str) -> bool {
    if !s.starts_with(a) {
        return false;
    }
    let rest = &s[a.len()..];
    b.is_empty() || rest.ends_with(b)
}

// ------------------------------------------------------------------ 差分提取与防脏词护栏

fn is_latin_word_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '_' | '-')
}

fn is_han(c: char) -> bool {
    matches!(
        c as u32,
        0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xF900..=0xFAFF | 0x20000..=0x2FA1F
    )
}

fn is_num_or_time_only(s: &str) -> bool {
    const ALLOWED: &str = "0123456789零一二三四五六七八九十百千万亿两点分秒时年月日周星期号:%-/.:,，。 ";
    s.chars().all(|c| c.is_whitespace() || ALLOWED.contains(c))
}

fn is_cn_stopword(s: &str) -> bool {
    matches!(
        s,
        "这个" | "那个" | "这些" | "那些" | "这样" | "那样" | "这里" | "那里"
            | "一个" | "一种" | "一下" | "一些" | "就是" | "然后" | "因为" | "所以"
            | "但是" | "不过" | "还是" | "或者" | "而且" | "如果" | "虽然" | "其实"
            | "什么" | "怎么" | "为什么" | "可以" | "没有" | "不是" | "不会" | "不要"
            | "不能" | "自己" | "我们" | "你们" | "他们" | "觉得" | "感觉" | "应该"
            | "可能" | "比较" | "有点" | "非常" | "已经" | "现在" | "之前" | "以后"
            | "好吧" | "好的" | "行吧" | "还有" | "也是" | "都是"
    )
}

/// 单个字母（「J → g」）换到哪句话里都会误伤，直接不学。
fn is_single_letter(s: &str) -> bool {
    s.len() == 1 && s.as_bytes()[0].is_ascii_alphabetic()
}

/// 中文序数词（第一、第二、第1、第一年、第一次、第一个）与常见数词/数量短语（一两、两个、三个）。
/// 这类词是日常高频表达，被听成任何别的东西都不能学成全局替换。
fn is_cn_ordinal_or_quantifier(s: &str) -> bool {
    let t = s.trim();
    let chars: Vec<char> = t.chars().collect();
    if chars.is_empty() {
        return false;
    }
    let is_num = |c: char| matches!(c, '零' | '一' | '二' | '三' | '四' | '五' | '六' | '七' | '八' | '九' | '十' | '百' | '千' | '万' | '两') || c.is_ascii_digit();
    let is_quant = |c: char| matches!(
        c,
        '个' | '次' | '年' | '天' | '月' | '日' | '点' | '条' | '位' | '名' | '种' | '样' | '步' | '批'
            | '段' | '章' | '页' | '句' | '张' | '只' | '件' | '台' | '辆' | '本' | '套' | '份' | '层'
            | '级' | '倍' | '成' | '周' | '秒' | '分' | '时' | '岁' | '元' | '块' | '米' | '号' | '届'
            | '版' | '轮' | '遍' | '趟' | '回' | '下'
    );
    if chars[0] == '第' && chars.len() >= 2 && is_num(chars[1]) {
        return true;
    }
    if chars[0] != '第' && is_num(chars[0]) {
        if chars.iter().all(|&c| is_num(c)) {
            return true;
        }
        if chars.len() >= 2 && chars.len() <= 4 {
            let num_then_quant = chars[1..].iter().all(|&c| is_num(c) || is_quant(c))
                && chars[1..].iter().any(|&c| is_quant(c));
            if num_then_quant {
                return true;
            }
        }
    }
    false
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct DiffSpan {
    p0: usize,
    p1: usize,
    r0: usize,
    r1: usize,
}

fn lcs_diff_spans(p: &[char], r: &[char]) -> Vec<DiffSpan> {
    let n = p.len();
    let m = r.len();
    let band = if n <= 800 && m <= 1200 { n.max(m) } else { 96 };
    if n.max(m) > 16_384 || n.abs_diff(m) > band {
        return Vec::new();
    }
    let width = (2 * band + 1).min(m + 1);
    let index = |i: usize, j: usize| i * width + j - i.saturating_sub(band);
    let mut dp = vec![0u16; (n + 1) * width];
    for i in (0..n).rev() {
        for j in (i.saturating_sub(band)..m.min(i + band + 1)).rev() {
            dp[index(i, j)] = if p[i] == r[j] {
                dp[index(i + 1, j + 1)] + 1
            } else {
                let down = if i < j + band { dp[index(i + 1, j)] } else { 0 };
                let across = if j < i + band { dp[index(i, j + 1)] } else { 0 };
                down.max(across)
            };
        }
    }

    let mut matches: Vec<(usize, usize)> = Vec::new();
    let (mut i, mut j) = (0, 0);
    while i < n && j < m {
        if p[i] == r[j] {
            matches.push((i, j));
            i += 1;
            j += 1;
        } else if j == i + band || (i < j + band && dp[index(i + 1, j)] >= dp[index(i, j + 1)]) {
            i += 1;
        } else {
            j += 1;
        }
    }

    let mut spans = Vec::new();
    let (mut pi, mut rj) = (0, 0);
    for (mi, mj) in matches {
        if mi > pi || mj > rj {
            spans.push(DiffSpan { p0: pi, p1: mi, r0: rj, r1: mj });
        }
        pi = mi + 1;
        rj = mj + 1;
    }
    if n > pi || m > rj {
        spans.push(DiffSpan { p0: pi, p1: n, r0: rj, r1: m });
    }
    spans
}

fn expand_latin_boundary(span: &mut DiffSpan, p: &[char], r: &[char]) {
    while span.p0 > 0 && is_latin_word_char(p[span.p0 - 1]) {
        span.p0 -= 1;
        if span.r0 > 0 && r[span.r0 - 1] == p[span.p0] {
            span.r0 -= 1;
        }
    }
    while span.r0 > 0 && is_latin_word_char(r[span.r0 - 1]) {
        span.r0 -= 1;
        if span.p0 > 0 && p[span.p0 - 1] == r[span.r0] {
            span.p0 -= 1;
        }
    }
    while span.p1 < p.len() && is_latin_word_char(p[span.p1]) {
        if span.r1 < r.len() && r[span.r1] == p[span.p1] {
            span.r1 += 1;
        }
        span.p1 += 1;
    }
    while span.r1 < r.len() && is_latin_word_char(r[span.r1]) {
        if span.p1 < p.len() && p[span.p1] == r[span.r1] {
            span.p1 += 1;
        }
        span.r1 += 1;
    }
}

/// 单字改动左右各补几个字，凑成一个完整的词：先看改后成词的，优先原词不成词、其次取长；
/// 改后查不到的可能是地名人名（「平坦 → 平潭」），就按原词的边界取。
fn whole_word(p: &[char], r: &[char], sp: &DiffSpan) -> Option<(usize, usize)> {
    let is_word = |v: &[char]| crate::dict::is_common_zh_word(&v.iter().collect::<String>());
    let same = |i: usize, j: usize| p[i] == r[j] && is_han(p[i]);
    let back = (1..=3).take_while(|&n| sp.p0 >= n && sp.r0 >= n && same(sp.p0 - n, sp.r0 - n)).count();
    let ahead = (0..3).take_while(|&n| sp.p1 + n < p.len() && sp.r1 + n < r.len() && same(sp.p1 + n, sp.r1 + n)).count();
    (0..=back)
        .flat_map(|b| (0..=ahead).map(move |a| (b, a)))
        .filter(|&(b, a)| (1..=3).contains(&(a + b)))
        .map(|(b, a)| (is_word(&r[sp.r0 - b..sp.r1 + a]), !is_word(&p[sp.p0 - b..sp.p1 + a]), a + b, (b, a)))
        .filter(|&(right, wrong_odd, _, _)| right || !wrong_odd)
        .max()
        .map(|(.., span)| span)
}

fn word_added_or_removed(wrong: &str, right: &str) -> bool {
    let (a, b): (Vec<_>, Vec<_>) = (wrong.split_whitespace().collect(), right.split_whitespace().collect());
    let (short, long) = if a.len() < b.len() { (a, b) } else { (b, a) };
    !short.is_empty() && short.len() < long.len() && (long.starts_with(&short) || long.ends_with(&short))
}

fn is_latin_gap(slice: &[char]) -> bool {
    !slice.is_empty()
        && slice.len() <= 2
        && slice.iter().all(|c| c.is_whitespace() || matches!(c, '-' | '_' | '.'))
}

pub fn corrections(pasted: &str, prefix: &str, suffix: &str, after: &str) -> Vec<Edit> {
    corrections_why(pasted, prefix, suffix, after).unwrap_or_default()
}

/// 从「识别原话 → 整理成品」里抽取 1~16 字的非标点差异对（返回 `(wrong, right)`），供手机「收词」面板做一键候选芯片。
/// 不设过滤阈值，只剔除纯标点/超长/相同项，避免把整句改写推荐给用户。
pub fn suggest_pairs(raw: &str, polished: &str) -> Vec<(String, String)> {
    let p: Vec<char> = raw.chars().collect();
    let r: Vec<char> = polished.chars().collect();
    if p.is_empty() || r.is_empty() || raw == polished {
        return Vec::new();
    }
    let mut spans = lcs_diff_spans(&p, &r);
    for s in &mut spans {
        expand_latin_boundary(s, &p, &r);
    }
    let bad = |w: &str| {
        w.chars().count() > 16
            || !w.chars().any(char::is_alphanumeric)
            || w.contains(['\n', '\r', '\t', '。', '，', '！', '？', '、', '；', '：', ',', '!', '?', ';', ':', '"', '\'', '“', '”', '‘', '’', '（', '）', '(', ')', '【', '】', '[', ']', '—', '…', '·'])
    };
    let mut out: Vec<(String, String)> = Vec::new();
    for sp in spans {
        if sp.p0 == sp.p1 || sp.r0 == sp.r1 {
            continue;
        }
        let wrong = p[sp.p0..sp.p1].iter().collect::<String>().trim().to_owned();
        let right = r[sp.r0..sp.r1].iter().collect::<String>().trim().to_owned();
        if wrong.is_empty() || right.is_empty() || wrong == right || bad(&wrong) || bad(&right) || is_single_letter(&wrong) || is_single_letter(&right) {
            continue;
        }
        if !out.iter().any(|(w, x)| w == &wrong && x == &right) {
            out.push((wrong, right));
        }
        if out.len() >= 8 {
            break;
        }
    }
    out
}

pub fn corrections_why(pasted: &str, prefix: &str, suffix: &str, after: &str) -> Result<Vec<Edit>, &'static str> {
    let Some(revised) = after.strip_prefix(prefix).and_then(|s| s.strip_suffix(suffix)) else {
        return Err("改到了粘贴段外面");
    };
    if revised == pasted || revised.is_empty() {
        return Err("粘贴段没变或被删光");
    }
    let original: Vec<_> = pasted.chars().collect();
    let changed: Vec<_> = revised.chars().collect();
    let common = original.iter().zip(&changed).take_while(|(a, b)| a == b).count();
    let left = common.saturating_sub(32);
    let right = original[common..]
        .iter()
        .rev()
        .zip(changed[common..].iter().rev())
        .take_while(|(a, b)| a == b)
        .count()
        .saturating_sub(32);
    let p = &original[left..original.len() - right];
    let r = &changed[left..changed.len() - right];
    let mut spans = lcs_diff_spans(p, r);
    while let Some(last) = spans.last() {
        if last.p0 == p.len() && last.p1 == p.len() && last.r1 == r.len() {
            spans.pop();
        } else {
            break;
        }
    }
    spans.retain(|s| !(s.p0 == s.p1 && r[s.r0..s.r1].iter().all(|c| c.is_whitespace())));
    if spans.is_empty() {
        return Err("只在末尾接着写或加了换行");
    }

    for s in &mut spans {
        expand_latin_boundary(s, p, r);
    }
    let mut merged: Vec<DiffSpan> = Vec::new();
    for s in spans {
        if let Some(prev) = merged.last_mut() {
            let touch = s.p0 <= prev.p1 || s.r0 <= prev.r1;
            let latin_bridge = s.p0 >= prev.p1
                && s.r0 >= prev.r1
                && is_latin_gap(&p[prev.p1..s.p0])
                && is_latin_gap(&r[prev.r1..s.r0])
                && prev.p1 > prev.p0
                && is_latin_word_char(p[prev.p1 - 1])
                && s.p0 < p.len()
                && is_latin_word_char(p[s.p0]);
            if touch || latin_bridge {
                prev.p0 = prev.p0.min(s.p0);
                prev.p1 = prev.p1.max(s.p1);
                prev.r0 = prev.r0.min(s.r0);
                prev.r1 = prev.r1.max(s.r1);
                continue;
            }
        }
        merged.push(s);
    }

    let replaced: usize = merged.iter().map(|s| s.p1 - s.p0).sum();
    let rewrite = replaced * 10 > original.len() * 8;
    if merged.len() > 6 {
        return Err("改动超过 6 处");
    }
    if rewrite && merged.len() > 1 {
        return Err("改动超过八成，算重写");
    }
    let edits: Vec<Edit> = merged
        .into_iter()
        .filter_map(|mut sp| {
            if sp.p0 == sp.p1 || sp.r0 == sp.r1 {
                return None;
            }
            let mut auto = !rewrite;
            let x = &p[sp.p0..sp.p1];
            let y = &r[sp.r0..sp.r1];
            if rewrite
                && (x.len() > 4 || y.len() > 4)
                && !x.iter().all(|c| is_latin_word_char(*c) || *c == ' ')
            {
                return None;
            }
            if is_num_or_time_only(&x.iter().collect::<String>())
                && is_num_or_time_only(&y.iter().collect::<String>())
            {
                return None;
            }
            if x.len() == 1 && y.len() == 1 && is_han(x[0]) && is_han(y[0]) {
                const SINGLE_FUNC_HAN: &str =
                    "的地得再在他她它吗嘛吧呢了这那我你也就都还又只很太最把被让给向从到和与或并而但啊呀哦噢哈嗯";
                if SINGLE_FUNC_HAN.contains(x[0]) || SINGLE_FUNC_HAN.contains(y[0]) {
                    return None;
                }
                // 只改了半个词：补成完整的词（最长 4 字），补不成就不学。
                let (back, ahead) = whole_word(p, r, &sp)?;
                sp.p0 -= back;
                sp.r0 -= back;
                sp.p1 += ahead;
                sp.r1 += ahead;
            }
            let wrong = p[sp.p0..sp.p1].iter().collect::<String>().trim().to_owned();
            let right = r[sp.r0..sp.r1].iter().collect::<String>().trim().to_owned();
            if wrong == right
                || (is_num_or_time_only(&wrong) && is_num_or_time_only(&right))
                || word_added_or_removed(&wrong, &right)
                || is_cn_stopword(&wrong)
                || is_cn_stopword(&right)
                || is_cn_ordinal_or_quantifier(&wrong)
                || is_single_letter(&wrong)
                || is_single_letter(&right)
            {
                return None;
            }
            for word in [&wrong, &right] {
                if word.chars().count() > 32
                    || !word.chars().any(char::is_alphanumeric)
                    || word.contains(['\n', '。', '，', '！', '？', ',', '!', '?'])
                {
                    return None;
                }
            }
            if wrong.chars().count() == 1 || right.chars().count() == 1 {
                auto = false;
            }
            if is_num_or_time_only(&wrong)
                || crate::dict::is_common_english_word(&wrong)
                || crate::dict::is_common_zh_word(&wrong)
                || crate::dict::is_short_code(&wrong)
                || crate::dict::is_short_code(&right)
            {
                auto = false;
            }
            let han_only = |w: &str| w.chars().any(is_han) && !w.chars().any(|c| c.is_ascii_alphabetic());
            let ascii_only = |w: &str| w.chars().any(|c| c.is_ascii_alphabetic()) && !w.chars().any(is_han);
            // 纯中文、两边字数差 2 个以上（「无视 → 重启断掉」「报了个诊断 → 误杀」）多半是改意思而不是听错，直接丢弃。
            if han_only(&wrong) && han_only(&right) && wrong.chars().count().abs_diff(right.chars().count()) >= 2 {
                return None;
            }
            // 较长纯中文词改写成纯英文单词（如「评测指标 → benchmark」「一代一代的 → Intelligent」）常见于意译/换措辞，直接丢弃。
            if han_only(&wrong) && wrong.chars().count() >= 4 && ascii_only(&right) && !right.contains(' ') {
                return None;
            }
            Some(Edit { wrong, right, auto })
        })
        .collect();
    if edits.is_empty() {
        Err("改动是纯增删、虚词、数字或带标点")
    } else {
        Ok(edits)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn extract_correction(pasted: &str, prefix: &str, suffix: &str, after: &str) -> Option<(String, String)> {
        let mut changes = corrections(pasted, prefix, suffix, after);
        if changes.len() != 1 {
            return None;
        }
        changes.pop().map(|c| (c.wrong, c.right))
    }

    #[test]
    fn stable_edits_report_once_and_resume_after_ime() {
        let mut p = PendingEdit::default();
        let ms = Duration::from_millis;
        assert!(!p.observe("pin".into(), ms(0)));
        assert!(!p.observe("拼音".into(), ms(700)));
        assert!(!p.observe("拼音".into(), ms(1200)));
        assert!(p.observe("拼音".into(), ms(1600)));
        assert!(!p.observe("拼音".into(), ms(3000)));
        p.clear();
        assert!(!p.observe("拼音和山谷".into(), ms(3100)));
        assert!(p.observe("拼音和山谷".into(), ms(4010)));
    }

    #[test]
    fn chromium_stale_composition_is_not_composing() {
        let s = |t: &str| t.to_string();
        let mut ime = ImeWatch::new(s("抱枕"));
        assert!(!ime.update(s("抱枕"), false));
        assert!(!ime.update(s("抱枕"), true));
        assert!(ime.update(s("b"), false));
        assert!(ime.update(s("bao'zhen"), false));
        assert!(!ime.update(s("保真"), true));
        assert!(!ime.update(s("保真"), false));
        assert!(ime.update(s("duan"), true));
        assert!(!ime.update(s("duan"), true));
        assert!(ime.update(s("wen"), false));
        assert!(!ime.update(s(""), false));
    }

    #[test]
    fn learn_diff_and_anti_dirty_word_guards() {
        assert_eq!(
            extract_correction("今天用 cloud code 写完这个模块", "", "", "今天用 Claude Code 写完这个模块"),
            Some(("cloud code".into(), "Claude Code".into()))
        );
        assert!(corrections("发给千问模型", "", "", "发给 Qwen 模型")[0].auto);
        assert!(!corrections("调一下精神测试", "", "", "调一下轻声测试")[0].auto);
        // 历史踩坑的脏词模式：长中文换英文意译直接丢弃，短大写/字母数字代号绝不自动写入全局词典。
        assert!(corrections("看下这个评测指标如何", "", "", "看下这个benchmark如何").is_empty());
        assert!(corrections("一代一代的演进", "", "", "Intelligent演进").is_empty());
        let fid = corrections("发到 FID 上", "", "", "发到 爱发电 上");
        assert!(!fid[0].auto);
        let pth = corrections("加载 PTH 权重", "", "", "加载 BTH 权重");
        assert!(!pth[0].auto);
        // 序数词/数量词被听成代号：直接不学（既不自动也不记）。
        assert!(corrections("就第一个没有问题", "", "", "就 D1 个没有问题").is_empty());
        assert!(corrections("就第一个没有问题", "", "", "就第1个没有问题").is_empty());
        let two = corrections("先等两个星期", "", "", "先等 D1 个星期");
        assert!(two.is_empty(), "{two:?}");
        // 短代号出现在 right 侧同样不自动硬替换。
        let d1r = corrections("看一下这个地铁一号线", "", "", "看一下这个 D1 号线");
        assert!(d1r.iter().all(|e| !e.auto));
        assert!(corrections("然后我们看看这个方案", "", "", "但是我们看看那个方案").is_empty());
        // 正常词条纠错仍自动学。
        let valley = corrections("用三股同步一下", "前面已有内容：", "（末尾）", "前面已有内容：用山谷同步一下（末尾）");
        assert_eq!(valley, vec![Edit { wrong: "三股".into(), right: "山谷".into(), auto: true }]);
        let cloud = corrections("今天用 cloud code 写完这个模块", "", "", "今天用 Claude Code 写完这个模块");
        assert_eq!(cloud, vec![Edit { wrong: "cloud code".into(), right: "Claude Code".into(), auto: true }]);
        // 收词候选：从原话与成品差异中提取非标点短对。
        let pairs = suggest_pairs("我这个山谷外立移动端", "我这个山谷Valley移动端");
        assert_eq!(pairs, vec![("外立".to_string(), "Valley".to_string())]);
    }

    #[test]
    fn modal_particles_deletions_and_appending_do_not_learn() {
        // 改语气词不学
        assert!(corrections("这样行吗", "", "", "这样行啊").is_empty());
        assert!(corrections("就这样吧", "", "", "就这样呢").is_empty());
        // 删句子不学
        assert!(corrections("第一句话保留，第二句话不要了", "", "", "第一句话保留").is_empty());
        // 接着往下写不学
        assert!(corrections("今天测试一下", "", "", "今天测试一下，顺便补充一点内容").is_empty());
        // 单个字母的改动直接丢弃，直接不学
        assert!(corrections("按 J 键", "", "", "按 g 键").is_empty());
        assert!(suggest_pairs("按 J 键", "按 g 键").is_empty());
        // 单字改动带上旁边一个字：改后成词、改前不成词就直接记住，补不成完整的词就不学。
        let single = corrections("用山股同步一下", "前面已有内容：", "（末尾）", "前面已有内容：用山谷同步一下（末尾）");
        assert_eq!(single, vec![Edit { wrong: "山股".into(), right: "山谷".into(), auto: true }]);
        assert!(!corrections("平坦的天气", "", "", "平潭的天气")[0].auto);
        assert!(corrections("我看到的天了", "", "", "我看到的帖了").is_empty());
        let long = corrections("人工治能的问题", "", "", "人工智能的问题");
        assert_eq!(long, vec![Edit { wrong: "人工治能".into(), right: "人工智能".into(), auto: true }]);
        let multi = corrections("用三股同步一下", "前面已有内容：", "（末尾）", "前面已有内容：用山谷同步一下（末尾）");
        assert_eq!(multi, vec![Edit { wrong: "三股".into(), right: "山谷".into(), auto: true }]);
    }
}
