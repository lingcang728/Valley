//! 屏幕文字的纯计算：多次读屏的合并、拼给整理的 `<screen>`、按和口述的相关度挑行。
//! 读屏本身（UIA、后台线程）在 `valley` 的 `win.rs` / `context.rs`。原文只在内存里用，不写盘。

use std::sync::OnceLock;

use regex::Regex;

/// 一次屏幕取词的结果。只在内存里用，不写盘、不进诊断（诊断只记字数和用时）。
#[derive(Default, Debug, Clone)]
pub struct ScreenText {
    pub title: String,
    pub before: String,
    pub after: String,
    pub visible: String,
}

/// 合并时最多留的可见文字（字）。深度润色只取最后 DEEP_SCREEN_MAX 字，这里多留一些给整理模型抽词。
pub const MERGED_MAX: usize = 20_000;

/// 标题、光标前后取最新的；可见文字 = 之前读到、这次已经看不见的行（多半是滚上去的）在前，这次看得见的在后。
pub fn merge(old: &mut ScreenText, new: ScreenText) {
    let now: std::collections::HashSet<&str> = new.visible.lines().map(str::trim).collect();
    let mut kept: Vec<&str> = old.visible.lines().filter(|l| !now.contains(l.trim())).collect();
    kept.extend(new.visible.lines());
    let all = kept.join("\n");
    let n = all.chars().count();
    let visible = if n > MERGED_MAX { all.chars().skip(n - MERGED_MAX).collect() } else { all };
    *old = ScreenText { visible, ..new };
}

/// 深度润色带的屏幕字数上限。2026-12-15 A/B：带约 4800 字纠错明显变好（Tablet Studio 屏幕→Typeless 的屏幕读取、
/// decision点mdcloud.exe→decisions.md、claude.exe），每次多约 2,100 token；1 万字要 4,400 token，钱翻倍。
pub const DEEP_SCREEN_MAX: usize = 6000;

/// 拼给深度润色的屏幕文字：窗口标题、光标前后（最贴近这次口述）、窗口里看得见的字。
/// 去掉像密码、密钥、链接的行，尖括号换掉，免得和提示词的标签混在一起。
/// `dictation` 为空时可见文字超了留靠下的；不空时按相关度挑行。
pub fn deep_text(t: &ScreenText, dictation: &str) -> String {
    let clean = |s: &str| -> String {
        s.lines()
            .filter(|l| !secret_line(l))
            .map(|l| l.replace(['<', '>'], " ").trim().to_string())
            .filter(|l| !l.is_empty())
            .collect::<Vec<_>>()
            .join("\n")
    };
    let tail = |s: String, n: usize| -> String { let c: Vec<char> = s.chars().collect(); c[c.len().saturating_sub(n)..].iter().collect() };
    let head = |s: String, n: usize| -> String { s.chars().take(n).collect() };
    let mut out = String::new();
    let title = clean(&t.title);
    if !title.is_empty() { out += &format!("窗口：{title}\n"); }
    let before = tail(clean(&t.before), 800);
    if !before.is_empty() { out += &format!("光标前：{before}\n"); }
    let after = head(clean(&t.after), 300);
    if !after.is_empty() { out += &format!("光标后：{after}\n"); }
    let room = DEEP_SCREEN_MAX.saturating_sub(out.chars().count());
    let visible = pick_lines(&clean(&t.visible), dictation, room);
    if !visible.is_empty() { out += &format!("屏幕：{visible}"); }
    out
}

/// 可见文字超过 `room` 字时挑哪些行。2026-12-15 实测：一段 2 分钟的口述边说边往上滚，合并后 1.7 万字，
/// 只留最后 6000 字就把说话时正看着的那段（40 块里截断了 36 块、eval/distill_targets.py、读屏）截掉了。
/// 现在：每行和口述共有的「键」（英文词、数字、相邻两字的模糊拼音）按稀有程度加权打分，分高的先放，
/// 剩下的空间给最靠下的行，最后按原顺序拼回去。口述为空时只留最后 `room` 字（和以前一样）。
pub fn pick_lines(visible: &str, dictation: &str, room: usize) -> String {
    let lines: Vec<&str> = visible.lines().collect();
    let size = |l: &str| l.chars().count() + 1;
    if lines.iter().map(|l| size(l)).sum::<usize>() <= room + 1 {
        return visible.to_string();
    }
    if dictation.trim().is_empty() {
        let c: Vec<char> = visible.chars().collect();
        return c[c.len().saturating_sub(room)..].iter().collect();
    }
    let want = sound_keys(dictation);
    let keyed: Vec<std::collections::HashSet<String>> =
        lines.iter().map(|l| sound_keys(l).into_iter().filter(|k| want.contains(k)).collect()).collect();
    let mut df = std::collections::HashMap::<&str, usize>::new();
    for k in keyed.iter().flatten() { *df.entry(k.as_str()).or_default() += 1; }
    let n = lines.len() as f64;
    let mut scored: Vec<(f64, usize)> = keyed.iter().enumerate()
        .map(|(i, ks)| (ks.iter().map(|k| (n / df[k.as_str()] as f64).ln()).sum::<f64>(), i))
        .filter(|(score, _)| *score > 0.0)
        .collect();
    scored.sort_by(|a, b| b.0.total_cmp(&a.0).then(b.1.cmp(&a.1)));
    let mut take = vec![false; lines.len()];
    let mut used = 0;
    for (_, i) in scored {
        if used + size(lines[i]) <= room { take[i] = true; used += size(lines[i]); }
    }
    for i in (0..lines.len()).rev() {
        if take[i] { continue; }
        if used + size(lines[i]) > room { break; }
        take[i] = true;
        used += size(lines[i]);
    }
    lines.iter().zip(take).filter(|(_, t)| *t).map(|(l, _)| *l).collect::<Vec<_>>().join("\n")
}

/// 一段文字的「键」：小写英文词和 2 位以上数字，加上连续汉字里相邻两字的模糊拼音（不计声调，
/// zh/ch/sh 当 z/c/s、后鼻音当前鼻音），所以「毒品」和「读屏」、「转路」和「转录」能对上。
pub fn sound_keys(text: &str) -> std::collections::HashSet<String> {
    use pinyin::ToPinyin;
    let mut keys = std::collections::HashSet::new();
    let lower = text.to_lowercase();
    for w in lower.split(|c: char| !c.is_ascii_alphanumeric()) {
        if w.len() >= 2 { keys.insert(w.to_string()); }
    }
    let fuzzy = |c: char| -> Option<String> {
        let p = c.to_pinyin()?.plain();
        let p = p.strip_prefix("zh").map(|r| format!("z{r}"))
            .or_else(|| p.strip_prefix("ch").map(|r| format!("c{r}")))
            .or_else(|| p.strip_prefix("sh").map(|r| format!("s{r}")))
            .unwrap_or_else(|| p.to_string());
        Some(p.strip_suffix('g').filter(|r| r.ends_with('n')).map(str::to_string).unwrap_or(p))
    };
    let mut prev: Option<String> = None;
    for c in text.chars() {
        let cur = if is_han(c) { fuzzy(c) } else { None };
        if let (Some(a), Some(b)) = (&prev, &cur) { keys.insert(format!("{a} {b}")); }
        prev = cur;
    }
    keys
}

pub fn secret_line(line: &str) -> bool {
    static SKIP: OnceLock<Regex> = OnceLock::new();
    SKIP.get_or_init(|| Regex::new(
        r"(?i)password|passwd|bearer|api[ _-]?key|token\s*[:=]|secret|private.key|sk-[a-z0-9]|密码|密钥|验证码|授权码|://|@"
    ).unwrap()).is_match(line)
}

pub fn is_han(c: char) -> bool {
    matches!(c, '\u{4E00}'..='\u{9FFF}' | '\u{3400}'..='\u{4DBF}')
}
