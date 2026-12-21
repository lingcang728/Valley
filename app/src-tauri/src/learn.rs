//! 纠错学习：
//! 粘贴成功且设置开启时观察输入框 60 秒（约 2.5 秒内读不到刚粘贴的文字就放弃）。
//! 读到的输入框文字只在内存里，观察结束即丢弃。多字词改一次就入词典并提示「撤销」；
//! 单字和虚词只进建议，在词典页确认。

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

/// 学词为什么没学，写进日志目录的 learn.log，方便以后对照（只记原因和程序名，不记输入框内容）。
pub(crate) fn log_line(app: &AppHandle, msg: &str) {
    use std::io::Write;
    use tauri::Manager;
    let Ok(dir) = app.path().app_log_dir() else { return };
    let _ = std::fs::create_dir_all(&dir);
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(dir.join("learn.log")) {
        let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        let _ = writeln!(f, "{secs} {msg}");
    }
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
    on_note: impl Fn(Note) + Send + 'static,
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
            let Some(uia) = crate::win::Uia::new() else { log_line(&app, "无障碍接口不可用"); return };
            let Some(el) = uia.focused() else { log_line(&app, "找不到焦点控件"); return };
            let same_field = || {
                crate::win::foreground() == target_hwnd &&
                    uia.field_id().as_ref() == Some(&field)
            };
            let permitted = || CANCEL_SEQ.load(Ordering::SeqCst) == cancel_seq && crate::config::learning_enabled();
            let app_name = crate::win::exe_name(target_hwnd);
            if !permitted() { log_line(&app, &format!("学词已关或被取消 app={app_name}")); return; }
            if !same_field() || crate::win::field_id(&el).as_ref() != Some(&field) {
                log_line(&app, &format!("粘贴后焦点不在原输入框 app={app_name}"));
                return;
            }
            let original = pasted.trim().to_owned();
            let pasted = original.as_str();
            let length = pasted.encode_utf16().count();
            let limit = length + 640;
            let mut baseline = None;
            // 浏览器、Electron 的输入框粘贴后要过一会儿才把文字交给无障碍接口，给足约 2.5 秒。
            for _ in 0..38 {
                if !permitted() || WATCH_SEQ.load(Ordering::SeqCst) != my_seq { return; }
                if !same_field() { log_line(&app, &format!("找基线时离开了输入框 app={app_name}")); return; }
                // Chromium 重建文字节点后旧 Range 可能停在粘贴时的内容。短输入框逐次重读。
                for window in [Some(crate::win::EditWindow::Value), Some(crate::win::EditWindow::Editor),
                    crate::win::EditWindow::near_caret(&el, length)]
                    .into_iter().flatten() {
                    let Some(raw) = window.read(&el, limit) else { continue };
                    let before = norm_nl(&raw);
                    let Some((prefix, suffix)) = before.split_once(pasted) else { continue };
                    if suffix.contains(pasted) { continue; }
                    baseline = Some((window, prefix.to_owned(), suffix.to_owned(), before));
                    break;
                }
                if baseline.is_some() { break; }
                std::thread::sleep(Duration::from_millis(65));
            }
            let Some((window, prefix, suffix, before)) = baseline else {
                log_line(&app, &format!("读不到刚粘贴的文字 app={app_name}"));
                return;
            };
            let events = uia.text_events(&el);
            let mut ime = ImeWatch::new(crate::win::composition_text(&el));
            let start = Instant::now();
            let mut pending = PendingEdit::default();
            let mut seen = std::collections::HashSet::new();
            let mut misses = 0;
            let mut enter = crate::win::ENTER_AT.load(Ordering::Relaxed);
            let mut recorded = false;
            let mut ended = "60 秒到";
            // 每次读输入框为什么没算改动（输入法组字中 / 和粘贴时一样 / 改到了粘贴段外），观察结束一并记下。
            let (mut n_ime, mut n_same, mut n_frame, mut n_read) = (0u32, 0u32, 0u32, 0u32);
            let mut record = |current: &str, after: &str| {
                let mut notes: Vec<Note> = Vec::new();
                let edits = match corrections_why(current, &prefix, &suffix, after) {
                    Ok(edits) => edits,
                    Err(why) => {
                        log_line(&app, &format!("改动未当作更正：{why} app={app_name}"));
                        Vec::new()
                    }
                };
                for edit in edits {
                    if !permitted() { return; }
                    let key = (crate::dict::norm_key(&edit.wrong), crate::dict::norm_key(&edit.right));
                    if !seen.insert(key) { continue; }
                    match crate::dict::record_correction(&edit.wrong, &edit.right, &app_name, edit.auto) {
                        Ok((true, Some(word))) => notes.push(Note {
                            text: format!("已学会 {} → {word}", edit.wrong),
                            undo: Some((edit.wrong.clone(), word)),
                        }),
                        Ok((true, None)) => notes.push(Note::plain(format!("已记下 {} → {}，在词典里确认", edit.wrong, edit.right))),
                        Err(_) => { on_note(Note::plain("学词保存失败，请在词典中重试")); return; }
                        _ => {}
                    }
                }
                if !notes.is_empty() {
                    let _ = app.emit("learned-updated", crate::dict::get_learned());
                    if notes.len() == 1 { on_note(notes.remove(0)); }
                    else { on_note(Note::plain(format!("已记录 {} 处更正", notes.len()))); }
                }
            };
            while start.elapsed() < Duration::from_secs(60) {
                let text_event = events.wait();
                if !permitted() { return; }
                if WATCH_SEQ.load(Ordering::SeqCst) != my_seq { ended = "开始了下一次听写"; break; }
                if !same_field() { ended = "离开了输入框"; break; }
                let key = crate::win::ENTER_AT.load(Ordering::Relaxed);
                let sent = key != enter;
                enter = key;
                let comp = crate::win::composition_text(&el);
                let live = ime.update(comp.clone(), text_event);
                let Some(raw) = window.read(&el, limit) else {
                    misses += 1;
                    if misses >= 3 { ended = "输入框读不到了"; break; }
                    continue;
                };
                misses = 0;
                n_read += 1;
                let mut after = norm_nl(&raw);
                if after.trim().is_empty() { ended = "输入框清空（多半已发送）"; break; }
                // 组字中的拼音还在输入框里时不算改动（否则 900 ms 不动就会把 baozhenduan 学成词）。
                if live && after.contains(comp.as_str()) {
                    n_ime += 1;
                    pending.clear();
                    continue;
                }
                if sent && after.ends_with('\n') && !suffix.ends_with('\n') { after.pop(); }
                if after == before || !matches_frame(&after, &prefix, &suffix) {
                    if after == before { n_same += 1 } else { n_frame += 1 }
                    pending.clear();
                } else if pending.observe(after, start.elapsed()) {
                    recorded = true;
                    record(&original, &pending.text);
                }
                // 回车也可能是输入法确认或插入换行，继续等真实的发送、失焦或下一次口述。
            }
            if pending.waiting && permitted() {
                recorded = true;
                record(&original, &pending.text);
            }
            if !recorded {
                log_line(&app, &format!(
                    "观察结束没有改动（{ended}；读到 {n_read} 次，和粘贴时一样 {n_same}，改到粘贴段外 {n_frame}，输入法组字中 {n_ime}） app={app_name}"
                ));
            }
        })
        .ok();
}

/// 学词结果提示。`undo` 是刚学会的（错词，正词），胶囊上给「撤销」。
#[derive(Clone, Debug)]
pub struct Note {
    pub text: String,
    pub undo: Option<(String, String)>,
}

impl Note {
    pub fn plain(text: impl Into<String>) -> Self {
        Self { text: text.into(), undo: None }
    }
}

// 两个词可以分开改；同一快照只结算一次，不等整整 60 秒或下一次录音。
/// 判断输入法是否正在组字。
/// 2026-12-15 在 Claude 输入框（Chromium，tiptap ProseMirror）实测：
/// - 组字时 GetActiveComposition 是拼音（"bao'zhen"），上屏后这个范围不清空，一直停在刚上屏的字上（"抱枕"），
///   直到下一次组字，所以「范围里有字」不等于在组字（之前因此整段观察都被当成组字中）；
/// - 组字过程中不发 Text_TextChanged，上屏、删字时才发。
/// 所以：范围在没有文字事件时变了，才算开始组字；来了文字事件，或范围清空，就算组字结束。
/// 同一轮里既有事件又变了范围时（上屏紧接着开始打下一串拼音），只有范围是纯拼音才算组字。
struct ImeWatch {
    last: String,
    live: bool,
}

impl ImeWatch {
    /// 观察开始时（刚粘贴完）不可能在组字，现有范围只当作上屏留下的旧范围。
    fn new(current: String) -> Self {
        Self { last: current, live: false }
    }

    fn update(&mut self, now: String, text_event: bool) -> bool {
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
        if self.waiting && now.saturating_sub(self.since) >= Duration::from_millis(900) {
            self.waiting = false;
            return true;
        }
        false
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

/// 扩到词边界后，一边的词正好是另一边开头或结尾的几个词（「3 → Qwen 3」「Claude Code → Code」），
/// 其实只是整词增删，不是更正（2026-12-15 实机：在「3.5」前补「Qwen」被记成「3 → Qwen  3」）。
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

#[derive(Debug, PartialEq, Eq)]
struct Edit {
    wrong: String,
    right: String,
    auto: bool,
}

#[cfg(test)]
fn corrections(pasted: &str, prefix: &str, suffix: &str, after: &str) -> Vec<Edit> {
    corrections_why(pasted, prefix, suffix, after).unwrap_or_default()
}

/// 同 `corrections`，学不到时说明是哪条规则挡的（写进 learn.log，不含文字内容）。
fn corrections_why(pasted: &str, prefix: &str, suffix: &str, after: &str) -> Result<Vec<Edit>, &'static str> {
    let Some(revised) = after.strip_prefix(prefix).and_then(|s| s.strip_suffix(suffix)) else {
        return Err("改到了粘贴段外面");
    };
    if revised == pasted || revised.is_empty() { return Err("粘贴段没变或被删光"); }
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
    if spans.is_empty() { return Err("只在末尾接着写或加了换行"); }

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
    if merged.len() > 6 { return Err("改动超过 6 处"); }
    if rewrite && merged.len() > 1 { return Err("改动超过八成，算重写"); }
    let edits: Vec<Edit> = merged.into_iter().filter_map(|mut sp| {
        if sp.p0 == sp.p1 || sp.r0 == sp.r1 { return None; }
        let mut auto = !rewrite;
        let x = &p[sp.p0..sp.p1];
        let y = &r[sp.r0..sp.r1];
        if rewrite && (x.len() > 4 || y.len() > 4) && !x.iter().all(|c| is_latin_word_char(*c) || *c == ' ') {
            return None;
        }
        if is_num_or_time_only(&x.iter().collect::<String>()) && is_num_or_time_only(&y.iter().collect::<String>()) { return None; }
        if x.len() == 1 && y.len() == 1 && is_han(x[0]) && is_han(y[0]) {
            if "的地得再在他她它吗嘛吧呢了".contains(x[0]) || "的地得再在他她它吗嘛吧呢了".contains(y[0]) { return None; }
            auto = false;
            // Suggest a local phrase for human confirmation. Never learn a lone character globally.
            if sp.p0 > 0 && sp.r0 > 0 && p[sp.p0-1] == r[sp.r0-1] && is_han(p[sp.p0-1]) {
                sp.p0 -= 1;
                sp.r0 -= 1;
            } else if sp.p1 < p.len() && sp.r1 < r.len() && p[sp.p1] == r[sp.r1] && is_han(p[sp.p1]) {
                sp.p1 += 1;
                sp.r1 += 1;
            } else { return None; }
        }
        let wrong = p[sp.p0..sp.p1].iter().collect::<String>().trim().to_owned();
        let right = r[sp.r0..sp.r1].iter().collect::<String>().trim().to_owned();
        if wrong == right || (is_num_or_time_only(&wrong) && is_num_or_time_only(&right))
            || word_added_or_removed(&wrong, &right) { return None; }
        for word in [&wrong, &right] {
            if word.chars().count() > 32 || !word.chars().any(char::is_alphanumeric)
                || word.contains(['\n', '。', '，', '！', '？', ',', '!', '?']) { return None; }
        }
        if wrong.chars().count() == 1 || right.chars().count() == 1 { auto = false; }
        // 纯数字/时间（如 24 → 2 sol）或常见高频英文词（如 head → have、Ultra → Astra）绝不自动生效为全局硬替换，进待确认。
        if is_num_or_time_only(&wrong) || valley_text::dict::is_common_english_word(&wrong) { auto = false; }
        // 纯中文、两边字数差 2 个以上（「报了个诊断 → 误杀」）多半是改意思而不是听错，进待确认（用户 2026-12-15 定）。
        let han_only = |w: &str| w.chars().any(is_han) && !w.chars().any(|c| c.is_ascii_alphabetic());
        if han_only(&wrong) && han_only(&right) && wrong.chars().count().abs_diff(right.chars().count()) >= 2 { auto = false; }
        Some(Edit { wrong, right, auto })
    }).collect();
    if edits.is_empty() { Err("改动是纯增删、单个虚词、数字或带标点") } else { Ok(edits) }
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
    fn stable_edits_report_once_and_resume_after_ime() {
        use super::{PendingEdit, Duration};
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

    /// 按 2026-12-15 在 Claude 输入框实测的序列回放：组字不发文字事件，上屏发事件但范围停在上屏的字上。
    #[test]
    fn chromium_stale_composition_is_not_composing() {
        use super::ImeWatch;
        let s = |t: &str| t.to_string();
        // 粘贴后开始观察，范围停在上一次上屏的「抱枕」上：不算组字，回车/删字的事件也不改变。
        let mut ime = ImeWatch::new(s("抱枕"));
        assert!(!ime.update(s("抱枕"), false));
        assert!(!ime.update(s("抱枕"), true));
        // 开始打拼音：范围变了且没有事件。
        assert!(ime.update(s("b"), false));
        assert!(ime.update(s("bao'zhen"), false));
        assert!(ime.update(s("bao'zhen"), false));
        // 空格上屏：事件 + 范围变成汉字。
        assert!(!ime.update(s("保真"), true));
        assert!(!ime.update(s("保真"), false));
        // 上屏后紧接着打下一串拼音，和上屏事件落在同一轮。
        assert!(ime.update(s("duan"), true));
        // 回车把拼音原样上屏：范围文字不变，只来了事件。
        assert!(!ime.update(s("duan"), true));
        assert!(!ime.update(s("duan"), false));
        // 原生控件：上屏后范围清空。
        assert!(ime.update(s("wen"), false));
        assert!(!ime.update(s(""), false));
    }

    /// 2026-12-15 实机：在「3.5」前补了「Qwen 」，被扩成「3 → Qwen  3」进了待确认。整词插入不是更正。
    #[test]
    fn inserting_a_word_next_to_latin_is_not_a_correction() {
        for (pasted, after) in [
            ("发给 3.5，它", "发给 Qwen 3.5，它"), ("发给 3.5，它", "发给 Qwen  3.5，它"),
            ("发给3.5，它", "发给Qwen 3.5，它"), ("用 Claude 写", "用 Claude Code 写"),
            ("用 Claude Code 写", "用 Code 写"),
        ] {
            assert_eq!(super::corrections_why(pasted, "", "", after), Err("改动是纯增删、单个虚词、数字或带标点"), "{pasted} -> {after}");
        }
        // 只增删空格的合词、拆词仍然要学。
        assert_eq!(extract_correction("用 Type less 写", "", "", "用 Typeless 写"), Some(("Type less".into(), "Typeless".into())));
    }

    #[test]
    fn distant_corrections_in_one_long_dictation() {
        let middle = "这是一段很长的口述。".repeat(240);
        let edits = super::corrections(&format!("打开 tabless。{middle}启动 viorealy。"), "", "",
            &format!("打开 Typeless。{middle}启动 VioRelay。"));
        assert_eq!(edits.iter().map(|e| e.right.as_str()).collect::<Vec<_>>(), ["Typeless", "VioRelay"]);
    }

    #[test]
    fn edits_outside_the_paste_are_ignored() {
        let reason = super::corrections_why("打开 tabless", "甲", "乙", "丙打开 Typeless乙").err();
        assert_eq!(reason, Some("改到了粘贴段外面"));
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
                "我们用 viorealy 录一段音",
                "",
                "",
                "我们用 VioRelay 录一段音，等会再发给你"
            ),
            Some(("viorealy".into(), "VioRelay".into()))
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
    fn local_edits_preserve_context_and_require_confirmation_when_ambiguous() {
        let edits = super::corrections("去沙县吃扁肉", "", "", "去沙县吃扁食");
        assert_eq!(edits[0].wrong, "扁肉");
        assert_eq!(edits[0].right, "扁食");
        assert!(!edits[0].auto);
        let short = super::corrections("tabless", "", "", "Typeless");
        assert_eq!(short[0].right, "Typeless");
        assert!(!short[0].auto);
        let long = "普通句子。".repeat(300);
        let edits = super::corrections(&format!("{long}请打开 tabless。"), "", "", &format!("{long}请打开 Typeless。"));
        assert_eq!(edits[0].right, "Typeless");
        assert!(edits[0].auto);
        assert!(super::corrections("打开 tabless", "甲", "乙", "丙打开 Typeless乙").is_empty());
        assert!(super::corrections("一共三点", "", "", "一共四点").is_empty());
        // 改意思（字数差 2 个以上的纯中文）进待确认；听错的同长度词和改成英文的照旧直接生效。
        let meaning = super::corrections("它报了个诊断，说是", "", "", "它误杀，说是");
        assert_eq!((meaning[0].wrong.as_str(), meaning[0].right.as_str(), meaning[0].auto), ("报了个诊断", "误杀", false));
        assert!(super::corrections("调一下精神测试", "", "", "调一下轻声测试")[0].auto);
        assert!(super::corrections("发给千问模型", "", "", "发给 Qwen 模型")[0].auto);
        // 纯数字（24 → 2 sol）和常见高频英文词（head → have、Ultra → Astra）绝不自动生效为全局硬替换，进待确认。
        let num = super::corrections("用24跑这个任务", "", "", "用2 sol跑这个任务");
        assert_eq!((num[0].wrong.as_str(), num[0].right.as_str(), num[0].auto), ("24", "2 sol", false));
        let common_en = super::corrections("小米 13 Ultra 手机", "", "", "小米 13 Astra 手机");
        assert_eq!((common_en[0].wrong.as_str(), common_en[0].right.as_str(), common_en[0].auto), ("Ultra", "Astra", false));
        let head = super::corrections("check the head file", "", "", "check the have file");
        assert_eq!((head[0].wrong.as_str(), head[0].right.as_str(), head[0].auto), ("head", "have", false));
    }
}
