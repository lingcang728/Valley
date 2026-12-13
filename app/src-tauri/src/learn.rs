//! 纠错学习：
//! 粘贴成功且设置开启时观察输入框 60 秒（读不到文字的控件会立刻放弃）。
//! 读到的输入框文字只在内存里，观察结束即丢弃；稳定或发送后提取短词更正，非常用词且无冲突的更正第 2 次自动收录，其余需确认。

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use tauri::{AppHandle, Emitter};

static WATCH_SEQ: AtomicU64 = AtomicU64::new(0);

static CANCEL_SEQ: AtomicU64 = AtomicU64::new(0);

pub fn finish_watch() {
    WATCH_SEQ.fetch_add(1, Ordering::SeqCst);
}

pub fn cancel_watch() {
    CANCEL_SEQ.fetch_add(1, Ordering::SeqCst);
    finish_watch();
}

fn norm_nl(s: &str) -> String {
    s.replace("\r\n", "\n").replace('\r', "\n")
}

/// 在后台线程观察刚刚粘贴过的输入框。
pub fn start_watch(
    app: AppHandle,
    target_hwnd: isize,
    field: Vec<i32>,
    pasted: String,
    on_note: impl Fn(String) + Send + 'static,
) {
    let pasted = norm_nl(&pasted);
    if pasted.trim().is_empty() {
        return;
    }
    let cancel_seq = CANCEL_SEQ.load(Ordering::SeqCst);
    let my_seq = WATCH_SEQ.fetch_add(1, Ordering::SeqCst) + 1;

    std::thread::Builder::new()
        .name("learn-watch".into())
        .spawn(move || {
            let Some(uia) = crate::win::Uia::new() else { return };
            let Some(el) = uia.focused() else { return };
            let same_field = || {
                crate::win::foreground() == target_hwnd &&
                    uia.field_id().as_ref() == Some(&field)
            };
            let permitted = || CANCEL_SEQ.load(Ordering::SeqCst) == cancel_seq && crate::config::learning_enabled();
            if !permitted() || !same_field() || crate::win::field_id(&el).as_ref() != Some(&field) { return; }
            let app_name = crate::win::exe_name(target_hwnd);
            let pasted = pasted.trim();
            let length = pasted.encode_utf16().count();
            let limit = length + 4096;
            let mut baseline = None;
            for _ in 0..8 {
                if !permitted() || !same_field() || WATCH_SEQ.load(Ordering::SeqCst) != my_seq { return; }
                // Chromium 重建文字节点后旧 Range 可能停在粘贴时的内容。优先读取完整短输入框，超长编辑器回退光标附近。
                for window in [Some(crate::win::EditWindow::Value), Some(crate::win::EditWindow::Editor),
                    crate::win::EditWindow::near_caret(&el, length)]
                    .into_iter().flatten() {
                    let Some(raw) = window.read(&el, limit) else { continue };
                    let before = norm_nl(&raw);
                    let Some((prefix, suffix)) = before.rsplit_once(pasted) else { continue };
                    baseline = Some((window, prefix.to_owned(), suffix.to_owned(), before));
                    break;
                }
                if baseline.is_some() { break; }
                std::thread::sleep(Duration::from_millis(65));
            }
            let Some((mut window, prefix, suffix, before)) = baseline else { return };
            let events = uia.text_events(&el);
            let start = Instant::now();
            let mut pending = PendingEdit::default();
            let mut seen = std::collections::HashSet::new();
            let mut misses = 0;
            let mut was_composing = false;
            let mut enter = crate::win::ENTER_AT.load(Ordering::Relaxed);
            let mut record = |after: &str| {
                let mut notes = Vec::new();
                for edit in corrections(pasted, &prefix, &suffix, after) {
                    if !permitted() { return; }
                    let key = (crate::dict::norm_key(&edit.wrong), crate::dict::norm_key(&edit.right));
                    if !seen.insert(key) { continue; }
                    match crate::dict::record_correction(&edit.wrong, &edit.right, &app_name, edit.auto) {
                        Ok((true, Some(word))) => notes.push(format!("已学会 {word}")),
                        Ok((true, None)) => notes.push(format!("已记下 {} → {}", edit.wrong, edit.right)),
                        Err(_) => { on_note("学词保存失败，请在词典中重试".into()); return; }
                        _ => {}
                    }
                }
                if !notes.is_empty() {
                    let _ = app.emit("learned-updated", crate::dict::get_learned());
                    if notes.len() == 1 { on_note(notes.remove(0)); }
                    else { on_note(format!("已记录 {} 处更正", notes.len())); }
                }
            };
            while start.elapsed() < Duration::from_secs(60) {
                events.wait();
                if !permitted() { return; }
                let now = start.elapsed();
                if WATCH_SEQ.load(Ordering::SeqCst) != my_seq || !same_field() {
                    if !was_composing {
                        if let Some(snapshot) = pending.take_if_settled(now, 250) {
                            record(&snapshot);
                        }
                    }
                    break;
                }
                let key = crate::win::ENTER_AT.load(Ordering::Relaxed);
                let sent = key != enter;
                enter = key;
                if crate::win::composing(&el) {
                    was_composing = true;
                    pending.clear();
                    continue;
                }
                was_composing = false;
                let Some(raw) = window.read_or_refresh(&el, length, limit) else {
                    misses += 1;
                    if misses >= 3 {
                        if let Some(snapshot) = pending.take_if_settled(now, 250) {
                            record(&snapshot);
                        }
                        break;
                    }
                    continue;
                };
                misses = 0;
                let mut after = norm_nl(&raw);
                if after.trim().is_empty() {
                    // 发送按钮或回车清空输入框：若是刚改完词提交，立刻结算上一次非组字态的改动。
                    let min_age = if sent { 0 } else { 150 };
                    if let Some(snapshot) = pending.take_if_settled(now, min_age) {
                        record(&snapshot);
                    }
                    break;
                }
                if sent && after.ends_with('\n') && !suffix.ends_with('\n') { after.pop(); }
                if after == before || !matches_frame(&after, &prefix, &suffix) {
                    pending.clear();
                } else if sent && pending.waiting && pending.text == after {
                    if let Some(snapshot) = pending.take_if_settled(now, 0) {
                        record(&snapshot);
                    }
                } else if pending.observe(after, now) {
                    record(&pending.text);
                }
                // 回车也可能是输入法确认或插入换行，继续等真实的发送、失焦或下一次口述。
            }
        })
        .ok();
}

// 两个词可以分开改；同一快照只结算一次，不等整整 60 秒或下一次录音。
#[derive(Default)]
struct PendingEdit {
    text: String,
    since: Duration,
    waiting: bool,
}

impl PendingEdit {
    fn clear(&mut self) {
        self.text.clear();
        self.waiting = false;
    }

    fn observe(&mut self, text: String, now: Duration) -> bool {
        if self.text != text {
            self.text = text;
            self.since = now;
            self.waiting = true;
        }
        if self.waiting && now.saturating_sub(self.since) >= Duration::from_millis(600) {
            self.waiting = false;
            return true;
        }
        false
    }

    fn take_if_settled(&mut self, now: Duration, min_age_ms: u64) -> Option<String> {
        if self.waiting && !self.text.is_empty() && now.saturating_sub(self.since) >= Duration::from_millis(min_age_ms) {
            self.waiting = false;
            return Some(self.text.clone());
        }
        None
    }
}

fn matches_frame(s: &str, a: &str, b: &str) -> bool {
    if !s.starts_with(a) {
        return false;
    }
    let rest = &s[a.len()..];
    b.is_empty() || rest.ends_with(b)
}

// ------------------------------------------------------------------ 差分提取与过滤规则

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

#[derive(Clone, Debug, PartialEq, Eq)]
struct DiffSpan {
    p0: usize,
    p1: usize,
    r0: usize,
    r1: usize,
}

/// 计算字符级 LCS，把连续的非相等区间聚合成 DiffSpan 列表。
fn lcs_diff_spans(p: &[char], r: &[char]) -> Vec<DiffSpan> {
    let n = p.len();
    let m = r.len();
    // 长口述只在主对角线两侧求解，两个改词相隔几千字也不必做全量平方差分。
    let band = if n <= 800 && m <= 1200 { n.max(m) } else { 96 };
    if n.max(m) > 16_384 || n.abs_diff(m) > band { return Vec::new(); }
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

    // 回溯出对齐路径：记录每个相等对 (pi, rj)。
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

fn is_latin_gap(slice: &[char]) -> bool {
    !slice.is_empty()
        && slice.len() <= 2
        && slice.iter().all(|c| c.is_whitespace() || matches!(c, '-' | '_' | '.'))
}

#[derive(Debug, PartialEq, Eq)]
struct Edit {
    wrong: String,
    right: String,
    auto: bool,
}

// Include the surrounding field in protection checks: the inserted words
// themselves may be plain Latin, but sit inside an address, literal or path.
fn safe_span(text: &str, protected: &[std::ops::Range<usize>], offsets: &[usize], a: usize, b: usize) -> bool {
    let (start, end) = (offsets[a], offsets[b]);
    !protected.iter().any(|r| r.start < end && start < r.end)
        && !crate::dict::joined_literal(text, start, end)
}

fn corrections(pasted: &str, prefix: &str, suffix: &str, after: &str) -> Vec<Edit> {
    let Some(revised) = after.strip_prefix(prefix).and_then(|s| s.strip_suffix(suffix)) else {
        return Vec::new();
    };
    if revised == pasted || revised.is_empty() { return Vec::new(); }
    let original: Vec<_> = pasted.chars().collect();
    let changed: Vec<_> = revised.chars().collect();
    // Bound quadratic diff work by trimming untouched context, even in a long dictation.
    let common = original.iter().zip(&changed).take_while(|(a,b)| a == b).count();
    let left = common.saturating_sub(32);
    let right = original[common..].iter().rev().zip(changed[common..].iter().rev())
        .take_while(|(a,b)| a == b).count().saturating_sub(32);
    let p = &original[left..original.len() - right];
    let r = &changed[left..changed.len() - right];
    let mut spans = lcs_diff_spans(p, r);
    // 忽略末尾纯新增（用户接着往下写，或按回车多了换行）。
    while let Some(last) = spans.last() {
        if last.p0 == p.len() && last.p1 == p.len() && last.r1 == r.len() {
            spans.pop();
        } else {
            break;
        }
    }
    // 过滤纯换行/纯空白的插入（比如在记事本里改完词原地按回车多出一个 \n）。
    spans.retain(|s| {
        !(s.p0 == s.p1 && r[s.r0..s.r1].iter().all(|c| c.is_whitespace()))
    });
    if spans.is_empty() { return Vec::new(); }

    // 每个改动段向两边扩到完整拉丁词边界，再把重叠、相邻或中间只隔空白/连字符的拉丁改动段合并（如 cloud code → Claude Code）。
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
    if merged.len() > 6 || (rewrite && merged.len() > 1) { return Vec::new(); }
    let before = format!("{prefix}{pasted}{suffix}");
    let before_protected = crate::text::protected_ranges(&before);
    let after_protected = crate::text::protected_ranges(after);
    let offsets = |s: &str| {
        s.char_indices().map(|(i, _)| i).chain(std::iter::once(s.len()))
            .skip(left).map(|i| prefix.len() + i).collect::<Vec<_>>()
    };
    let before_offsets = offsets(pasted);
    let after_offsets = offsets(revised);
    let single = merged.len() == 1;
    let mut edits: Vec<Edit> = merged.into_iter().filter_map(|mut sp| {
        if sp.p0 == sp.p1 || sp.r0 == sp.r1 { return None; }
        let x = &p[sp.p0..sp.p1];
        let y = &r[sp.r0..sp.r1];
        if rewrite && (x.len() > 4 || y.len() > 4) && !x.iter().all(|c| is_latin_word_char(*c) || *c == ' ') {
            return None;
        }
        let mut auto = !rewrite || (single && x.len() <= 16 && y.len() <= 16);
        if is_num_or_time_only(&x.iter().collect::<String>()) && is_num_or_time_only(&y.iter().collect::<String>()) { return None; }
        if x.len() == 1 && y.len() == 1 && is_han(x[0]) && is_han(y[0]) {
            if "的地得再在他她它吗嘛吧呢了".contains(x[0]) || "的地得再在他她它吗嘛吧呢了".contains(y[0]) { return None; }
            // Expand single-character Chinese correction to a 2-char phrase; never learn a lone character globally.
            if sp.p0 > 0 && sp.r0 > 0 && p[sp.p0-1] == r[sp.r0-1] && is_han(p[sp.p0-1]) {
                sp.p0 -= 1;
                sp.r0 -= 1;
            } else if sp.p1 < p.len() && sp.r1 < r.len() && p[sp.p1] == r[sp.r1] && is_han(p[sp.p1]) {
                sp.p1 += 1;
                sp.r1 += 1;
            } else { return None; }
        }
        if !safe_span(&before, &before_protected, &before_offsets, sp.p0, sp.p1)
            || !safe_span(after, &after_protected, &after_offsets, sp.r0, sp.r1) { return None; }
        let wrong = p[sp.p0..sp.p1].iter().collect::<String>().trim().to_owned();
        let right = r[sp.r0..sp.r1].iter().collect::<String>().trim().to_owned();
        if wrong == right || (is_num_or_time_only(&wrong) && is_num_or_time_only(&right)) { return None; }
        for word in [&wrong, &right] {
            if word.chars().count() > 32 || !word.chars().any(char::is_alphabetic)
                || word.split_whitespace().count() > 4
                || !word.chars().all(|c| c.is_alphanumeric() || " -_.’'".contains(c)) { return None; }
        }
        if wrong.chars().count() == 1 || right.chars().count() == 1 { auto = false; }
        Some(Edit { wrong, right, auto })
    }).collect();
    // Conflicting corrections in one insertion must not promote the first
    // spelling simply because it was encountered earlier in the snapshot.
    for i in 0..edits.len() {
        for j in i+1..edits.len() {
            if crate::dict::norm_key(&edits[i].wrong) == crate::dict::norm_key(&edits[j].wrong)
                && crate::dict::norm_key(&edits[i].right) != crate::dict::norm_key(&edits[j].right) {
                edits[i].auto = false;
                edits[j].auto = false;
            }
        }
    }
    edits
}

#[cfg(test)]
fn extract_correction(pasted: &str, prefix: &str, suffix: &str, after: &str) -> Option<(String, String)> {
    let mut changes = corrections(pasted, prefix, suffix, after);
    if changes.len() != 1 { return None; }
    changes.pop().map(|c| (c.wrong, c.right))
}

#[cfg(test)]
mod tests {
    use super::extract_correction;

    #[test]
    fn stable_edits_report_once_and_flush_on_submit() {
        use super::{PendingEdit, Duration};
        let mut p = PendingEdit::default();
        let ms = Duration::from_millis;
        assert!(!p.observe("pin".into(), ms(0)));
        assert!(!p.observe("拼音".into(), ms(400)));
        assert!(!p.observe("拼音".into(), ms(850)));
        assert!(p.observe("拼音".into(), ms(1000)));
        assert!(!p.observe("拼音".into(), ms(2000)));
        p.clear();
        assert!(!p.observe("拼音和山谷".into(), ms(2100)));
        // Too fresh for focus-loss flush, but immediate submit (Enter) still flushes.
        assert!(p.take_if_settled(ms(2200), 250).is_none());
        assert_eq!(p.take_if_settled(ms(2200), 0).as_deref(), Some("拼音和山谷"));
        assert!(p.take_if_settled(ms(2600), 0).is_none());
    }

    #[test]
    fn technical_edits_stay_out_of_learning_and_conflicts_need_review() {
        for (original, revised) in [
            ("打开 https://example.org/tabless", "打开 https://example.org/Typeless"),
            ("发给 tabless@example.org", "发给 Typeless@example.org"),
            ("打开 C:\\docs\\tabless.txt", "打开 C:\\docs\\Typeless.txt"),
            ("运行 \x60tabless run\x60", "运行 \x60Typeless run\x60"),
            ("检查 tabless.method", "检查 Typeless.method"),
            ("测试 --tabless", "测试 --Typeless"),
        ] {
            assert!(super::corrections(original, "", "", revised).is_empty(), "{original}");
        }
        assert!(super::corrections("tabless", "https://example.com/", "", "https://example.com/Typeless").is_empty());
        let mixed = super::corrections("先把克劳德代码打开看看", "", "", "先把Claude Code打开看看");
        assert_eq!(mixed.len(), 1);
        assert!(mixed[0].auto);
        let competing = super::corrections("打开 tabless 和 tabless", "", "", "打开 Typeless 和 Tablets");
        assert_eq!(competing.len(), 2);
        assert!(competing.iter().all(|x| !x.auto));
    }

    #[test]
    fn distant_corrections_in_one_long_dictation() {
        let middle = "这是一段很长的口述。".repeat(240);
        let edits = super::corrections(&format!("打开 tabless。{middle}启动 soundrealy。"), "", "",
            &format!("打开 Typeless。{middle}启动 SoundRelay。"));
        assert_eq!(edits.iter().map(|e| e.right.as_str()).collect::<Vec<_>>(), ["Typeless", "SoundRelay"]);
    }

    #[test]
    fn learn_diff_cases() {
        // 拉丁词组边界扩展：cloud code → Claude Code
        assert_eq!(
            extract_correction(
                "今天用 cloud code 写完这个模块",
                "备忘：",
                "",
                "备忘：今天用 Claude Code 写完这个模块"
            ),
            Some(("cloud code".into(), "Claude Code".into()))
        );
        // 末尾接着往下写被忽略
        assert_eq!(
            extract_correction(
                "我们用 soundrealy 录一段音",
                "",
                "",
                "我们用 SoundRelay 录一段音，等会再发给你"
            ),
            Some(("soundrealy".into(), "SoundRelay".into()))
        );
        // 中文词改英文词
        assert_eq!(
            extract_correction(
                "先把克劳德代码打开看看",
                "",
                "",
                "先把Claude Code打开看看"
            ),
            Some(("克劳德代码".into(), "Claude Code".into()))
        );
        // 两边都只有 1 个汉字不学（的/得）
        assert_eq!(
            extract_correction("他跑的很快吧", "", "", "他跑得很快吧"),
            None
        );
        // 只改数字/时间不学
        assert_eq!(
            extract_correction("明天下午三点开会吧", "", "", "明天下午四点开会吧"),
            None
        );
        assert_eq!(
            extract_correction("会议改到 3:30 开始", "", "", "会议改到 4:00 开始"),
            None
        );
        // 纯删除不学
        assert_eq!(
            extract_correction("先删除多余的那个词再发", "", "", "先删除多余的再发"),
            None
        );
        // 纯插入不学
        assert_eq!(
            extract_correction("今天测试语音输入功能", "", "", "今天测试一下语音输入功能"),
            None
        );
        let edits = super::corrections(
            "打开 cloud code 和 grok 写代码", "", "", "打开 Claude Code 和 Grok 写代码",
        );
        assert_eq!(edits.len(), 2);
        assert_eq!(edits[0].right, "Claude Code");
        assert_eq!(edits[1].right, "Grok");
        // 改动超过 80% 不学
        assert_eq!(
            extract_correction("测试整段重写", "", "", "完全换了一句"),
            None
        );
    }

    #[test]
    fn local_edits_preserve_context_and_allow_chinese_and_short_auto_learning() {
        let edits = super::corrections("去沙县吃扁肉", "", "", "去沙县吃扁食");
        assert_eq!(edits[0].wrong, "扁肉");
        assert_eq!(edits[0].right, "扁食");
        assert!(edits[0].auto);
        let homophone = super::corrections("开启轻生测试", "", "", "开启轻声测试");
        assert_eq!(homophone[0].wrong, "轻生");
        assert_eq!(homophone[0].right, "轻声");
        assert!(homophone[0].auto);
        let short = super::corrections("tabless", "", "", "Typeless");
        assert_eq!(short[0].right, "Typeless");
        assert!(short[0].auto);
        let long = "普通句子。".repeat(300);
        let edits = super::corrections(&format!("{long}请打开 tabless。"), "", "", &format!("{long}请打开 Typeless。"));
        assert_eq!(edits[0].right, "Typeless");
        assert!(edits[0].auto);
        assert!(super::corrections("打开 tabless", "甲", "乙", "丙打开 Typeless乙").is_empty());
        assert!(super::corrections("一共三点", "", "", "一共四点").is_empty());
    }
}
