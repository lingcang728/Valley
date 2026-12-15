//! 只保留当前这次自然整理需要的候选词。原始窗口内容不进入会话和诊断报告。
use regex::Regex;
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

pub(crate) type Snapshot = Arc<Snap>;

/// 一次录音的屏幕：录音期间每隔几秒重读一遍前台窗口，和之前读到的合并（滚走的内容也留着），
/// 松键后不再读。只在内存里，随这次录音丢弃。
#[derive(Default)]
pub(crate) struct Snap {
    screen: Mutex<Option<Arc<Screen>>>,
    merged: Mutex<crate::win::ScreenText>,
    stopped: AtomicBool,
}

impl Snap {
    pub fn get(&self) -> Option<Arc<Screen>> {
        self.screen.lock().unwrap().clone()
    }

    pub fn set(&self, screen: Screen) {
        *self.screen.lock().unwrap() = Some(Arc::new(screen));
    }

    /// 录音结束（松键或取消）：后台不再重读。
    pub fn stop(&self) {
        self.stopped.store(true, Ordering::Release);
    }

    fn live(&self) -> bool {
        !self.stopped.load(Ordering::Acquire)
    }

    fn add(&self, t: crate::win::ScreenText, ms: u32) {
        let mut merged = self.merged.lock().unwrap();
        merge(&mut merged, t);
        let reads = self.get().map_or(0, |s| s.reads) + 1;
        let mut screen = from_parts(&merged);
        screen.ms = ms;
        screen.reads = reads;
        self.set(screen);
    }

    /// 发给深度润色的屏幕文字，可见文字超出预算时按和这次口述的相关度挑行（见 `pick_lines`）。
    pub fn deep_for(&self, dictation: &str) -> String {
        deep_text(&self.merged.lock().unwrap(), dictation)
    }
}

/// 合并时最多留的可见文字（字）。深度润色只取最后 DEEP_SCREEN_MAX 字，这里多留一些给整理模型抽词。
const MERGED_MAX: usize = 20_000;

/// 标题、光标前后取最新的；可见文字 = 之前读到、这次已经看不见的行（多半是滚上去的）在前，这次看得见的在后。
fn merge(old: &mut crate::win::ScreenText, new: crate::win::ScreenText) {
    let now: std::collections::HashSet<&str> = new.visible.lines().map(str::trim).collect();
    let mut kept: Vec<&str> = old.visible.lines().filter(|l| !now.contains(l.trim())).collect();
    kept.extend(new.visible.lines());
    let all = kept.join("\n");
    let n = all.chars().count();
    let visible = if n > MERGED_MAX { all.chars().skip(n - MERGED_MAX).collect() } else { all };
    *old = crate::win::ScreenText { visible, ..new };
}

/// 一次录音开始时屏幕上的字：`terms` 给整理模型当提示；`phrases` 是 3～6 字的中文片段和出现次数，
/// 只在内存里用来按读音纠错（鼠标红→鼠标宏），不写盘、不进诊断。
#[derive(Default, Debug)]
pub(crate) struct Screen {
    pub terms: Vec<String>,
    phrases: BTreeMap<String, usize>,
    /// 诊断用：读到多少字、用了多久。不存原文。
    pub chars: usize,
    pub ms: u32,
    /// 这次录音读了几遍屏幕。
    pub reads: u32,
    /// 给深度润色的屏幕文字（最多 DEEP_SCREEN_MAX 字）。只在内存里，随这次录音丢弃，不写盘、不进历史和日志。
    pub text: String,
}

/// 深度润色带的屏幕字数上限。2026-12-15 A/B：带约 4800 字纠错明显变好（Tablet Studio 屏幕→Typeless 的屏幕读取、
/// decision点mdcloud.exe→decisions.md、claude.exe），每次多约 2,100 token；1 万字要 4,400 token，钱翻倍。
pub(crate) const DEEP_SCREEN_MAX: usize = 6000;

/// 拼给深度润色的屏幕文字：窗口标题、光标前后（最贴近这次口述）、窗口里看得见的字。
/// 去掉像密码、密钥、链接的行，尖括号换掉，免得和提示词的标签混在一起。
/// `dictation` 为空时可见文字超了留靠下的；不空时按相关度挑行。
fn deep_text(t: &crate::win::ScreenText, dictation: &str) -> String {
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
fn pick_lines(visible: &str, dictation: &str, room: usize) -> String {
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
fn sound_keys(text: &str) -> std::collections::HashSet<String> {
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

fn secret_line(line: &str) -> bool {
    static SKIP: OnceLock<Regex> = OnceLock::new();
    SKIP.get_or_init(|| Regex::new(
        r"(?i)password|passwd|bearer|api[ _-]?key|token\s*[:=]|secret|private.key|sk-[a-z0-9]|密码|密钥|验证码|授权码|://|@"
    ).unwrap()).is_match(line)
}

/// 标题、光标前后、可见文字拼起来抽词。光标附近的字放最前面，同分时排在前。
pub(crate) fn from_parts(t: &crate::win::ScreenText) -> Screen {
    let all = format!("{}\n{}\n{}\n{}", t.title, t.before, t.after, t.visible);
    let mut screen = extract(&all);
    screen.chars = all.chars().count();
    screen.text = deep_text(t, "");
    screen
}

/// 录音期间两次读屏的间隔（上一遍读完起算）。一遍约 1.2～1.4 秒，都在后台线程。
const REREAD: std::time::Duration = std::time::Duration::from_secs(3);
/// 一次录音最多重读这么久，防止忘了松键时一直读。
const READ_FOR: std::time::Duration = std::time::Duration::from_secs(600);

pub(crate) fn capture(hwnd: isize) -> Snapshot {
    use std::sync::{Condvar, Weak};
    use std::time::{Duration, Instant};
    type Job = (isize, Weak<Snap>, Instant);
    // UIA 的跨进程调用可能卡住：只有一个读屏线程，录音和整理都不等它。新录音直接顶掉旧的。
    static SLOT: Mutex<Option<Job>> = Mutex::new(None);
    static WAKE: Condvar = Condvar::new();
    static WORKER: OnceLock<()> = OnceLock::new();
    WORKER.get_or_init(|| {
        let _ = std::thread::Builder::new()
            .name("visible-terms".into())
            .spawn(|| {
                let Some(uia) = crate::win::Uia::new() else {
                    return;
                };
                uia.relax_timeouts();
                let mut current: Option<Job> = None;
                let mut next = Instant::now();
                loop {
                    {
                        let mut slot = SLOT.lock().unwrap();
                        loop {
                            if let Some(job) = slot.take() {
                                current = Some(job);
                                break;
                            }
                            if current.is_none() {
                                slot = WAKE.wait(slot).unwrap();
                                continue;
                            }
                            let now = Instant::now();
                            if now >= next { break; }
                            slot = WAKE.wait_timeout(slot, next - now).unwrap().0;
                        }
                    }
                    let Some((window, sink, since)) = current.clone() else { continue };
                    let Some(snap) = sink.upgrade().filter(|s| s.live() && since.elapsed() < READ_FOR) else {
                        current = None;
                        continue;
                    };
                    let t0 = Instant::now();
                    // 第一次碰这个窗口：先打招呼让 Chromium 建无障碍树，等它建好再读（Typeless 等 30 ms，这里在后台多等一点）。
                    if crate::win::wake_accessibility(window) {
                        std::thread::sleep(Duration::from_millis(250));
                    }
                    // 大的 Electron 窗口 500 ms 常读不完（2026-12-15 短句一个词都没取到），给 2.5 秒。
                    if let Some(text) = uia.screen_text(window, t0 + Duration::from_millis(2500)) {
                        if snap.live() || snap.get().is_none() {
                            snap.add(text, t0.elapsed().as_millis() as u32);
                        }
                    }
                    next = Instant::now() + REREAD;
                }
            });
    });
    let snapshot = Snapshot::default();
    *SLOT.lock().unwrap() = Some((hwnd, Arc::downgrade(&snapshot), Instant::now()));
    WAKE.notify_one();
    snapshot
}

pub(crate) fn extract(text: &str) -> Screen {
    static TOKEN: OnceLock<Regex> = OnceLock::new();
    let token = TOKEN.get_or_init(|| Regex::new(
        r"(?:cargo|pnpm|npm|tauri|git|python|rustup)(?: +(?:--?)?[a-zA-Z][a-zA-Z0-9_.-]*){1,5}|(?:--)?[a-zA-Z][a-zA-Z0-9_]*(?:[.-][a-zA-Z0-9_]+)*"
    ).unwrap());
    // 中文没有空格，按「新词发现」的边界判断：一个词出现多次时左右邻字各不相同（或挨着标点、行首行尾）；
    // 一句话被重复显示时，它中间切出来的片段左右邻字永远一样，不算词（2026-12-15 实测「型榜单前十已」这类碎片）。
    const EDGE: &str = "的了是在和与及就都也还又我你他她它们这那个把被给让很要会能说着过吗呢吧啊呀哦嘛么而且或但并从对向";
    #[derive(Default)]
    struct Seen { count: usize, left: Vec<char>, right: Vec<char> }
    let mut han = BTreeMap::<String, Seen>::new();
    let mut counts = BTreeMap::<String, usize>::new();
    let mut phrases = BTreeMap::<String, usize>::new();
    for line in text.lines().filter(|s| !secret_line(s)) {
        for run in line.split(|c: char| !is_han(c)) {
            let chars: Vec<char> = run.chars().collect();
            for n in 3..=6 {
                for w in chars.windows(n) {
                    *phrases.entry(w.iter().collect()).or_default() += 1;
                }
            }
            for n in 2..=6.min(chars.len()) {
                for i in 0..=chars.len() - n {
                    let w = &chars[i..i + n];
                    if EDGE.contains(w[0]) || EDGE.contains(w[n - 1]) {
                        continue;
                    }
                    let seen = han.entry(w.iter().collect()).or_default();
                    seen.count += 1;
                    // 行首行尾、标点算「各不相同」的邻居，用不同的占位符记。
                    let l = if i == 0 { char::from_u32(0xE000 + seen.count as u32).unwrap() } else { chars[i - 1] };
                    let r = chars.get(i + n).copied().unwrap_or_else(|| char::from_u32(0xF000 + seen.count as u32).unwrap());
                    if !seen.left.contains(&l) { seen.left.push(l); }
                    if !seen.right.contains(&r) { seen.right.push(r); }
                }
            }
        }
        for m in token.find_iter(line) {
            let word = m.as_str();
            if word.is_ascii() {
                if !(3..=48).contains(&word.len())
                    || word.bytes().filter(u8::is_ascii_digit).count() > 4
                {
                    continue;
                }
                let technical = word.contains(['.', '-', '_', ' '])
                    || word.bytes().any(|c| c.is_ascii_uppercase());
                *counts.entry(word.to_owned()).or_default() += if technical { 4 } else { 1 };
            }
        }
    }
    for (word, seen) in han {
        if seen.count >= 2 && seen.left.len() >= 2 && seen.right.len() >= 2 {
            counts.insert(word, seen.count);
        }
    }
    let mut ranked: Vec<_> = counts
        .into_iter()
        .filter(|(_, count)| *count >= 2)
        .collect();
    ranked.sort_by_cached_key(|(s, count)| std::cmp::Reverse(((*count).min(6), s.chars().count())));
    let mut terms: Vec<String> = Vec::new();
    for (word, _) in ranked {
        if terms.iter().any(|s| s.contains(&word)) {
            continue;
        }
        terms.push(word);
        if terms.len() == 64 {
            break;
        }
    }
    Screen { terms, phrases, ..Default::default() }
}

fn is_han(c: char) -> bool {
    matches!(c, '\u{4E00}'..='\u{9FFF}' | '\u{3400}'..='\u{4DBF}')
}

/// 用屏幕上的字按读音纠正听写（鼠标红→鼠标宏、红按键→宏按键）。只换这样的：
/// 屏幕上有个 3～6 字的片段出现至少两次，听写里有同样长、每个字常用读音连声调都一样的一段；
/// 听写那段自己没出现在屏幕上；同一读音屏幕上只有这一种写法；不碰否定词、数字，换掉的字不是 的地得、他她它 这类。
pub(crate) fn sound_fix(text: &str, screen: &Screen) -> (String, Vec<(String, String)>) {
    use pinyin::ToPinyin;
    const KEEP: &str = "不没别无非未勿莫零一二两三四五六七八九十百千万亿半";
    const LOOSE: &str = "的地得他她它祂在再做作那哪象像吗嘛么呢呐啊呀哇吧了啦喽哦噢嗯唉诶欸哈呵咯己已以即既及其期起";
    let sound = |w: &[char]| -> Option<String> {
        w.iter().map(|c| c.to_pinyin().map(|p| p.with_tone_num_end())).collect::<Option<Vec<_>>>().map(|v| v.join(" "))
    };
    let mut by_sound = BTreeMap::<String, Option<&str>>::new();
    for (p, &n) in &screen.phrases {
        if n < 2 || p.chars().any(|c| KEEP.contains(c)) {
            continue;
        }
        if let Some(key) = sound(&p.chars().collect::<Vec<_>>()) {
            by_sound.entry(key).and_modify(|e| *e = None).or_insert(Some(p.as_str()));
        }
    }
    let mut chars: Vec<char> = text.chars().collect();
    let mut fixed = Vec::new();
    let mut done = vec![false; chars.len()];
    for n in (3..=6).rev() {
        let mut i = 0;
        while i + n <= chars.len() {
            let w = &chars[i..i + n];
            if done[i..i + n].iter().any(|&d| d) || !w.iter().all(|&c| is_han(c)) || w.iter().any(|&c| KEEP.contains(c)) {
                i += 1;
                continue;
            }
            let here: String = w.iter().collect();
            let found = (!screen.phrases.contains_key(&here))
                .then(|| sound(w)).flatten()
                .and_then(|k| by_sound.get(&k).copied().flatten());
            match found {
                Some(right) if right != here
                    && w.iter().zip(right.chars()).all(|(&a, b)| a == b || (!LOOSE.contains(a) && !LOOSE.contains(b))) =>
                {
                    fixed.push((here, right.to_owned()));
                    chars.splice(i..i + n, right.chars());
                    done[i..i + n].iter_mut().for_each(|d| *d = true);
                    i += n;
                }
                _ => i += 1,
            }
        }
    }
    (chars.into_iter().collect(), fixed)
}

/// 屏幕上出现至少两次、和口述里某一段读音（不计声调）一样但写法不同的 3～6 字片段，给整理模型当提示。
fn sound_hints(chunk: &str, screen: &Screen) -> Vec<String> {
    use pinyin::ToPinyin;
    let plain = |w: &[char]| -> Option<String> {
        w.iter().map(|c| c.to_pinyin().map(|p| p.plain())).collect::<Option<Vec<_>>>().map(|v| v.join(" "))
    };
    let chars: Vec<char> = chunk.chars().collect();
    let mut wanted = BTreeMap::<String, String>::new();
    for n in 3..=6 {
        for w in chars.windows(n).filter(|w| w.iter().all(|&c| is_han(c))) {
            if let Some(k) = plain(w) {
                wanted.entry(k).or_insert_with(|| w.iter().collect());
            }
        }
    }
    let mut out: Vec<String> = Vec::new();
    for (p, &count) in &screen.phrases {
        if count < 2 || chunk.contains(p.as_str()) || out.iter().any(|o| o.contains(p.as_str())) {
            continue;
        }
        let cs: Vec<char> = p.chars().collect();
        if plain(&cs).is_some_and(|k| wanted.get(&k).is_some_and(|said| !screen.phrases.contains_key(said))) {
            out.retain(|o| !p.contains(o.as_str()));
            out.push(p.clone());
            if out.len() >= 6 {
                break;
            }
        }
    }
    out
}

/// 诊断：读一次当前前台窗口，只报字数、用时、抽到的词、按读音给的提示和会换的词，不打印原文。
pub(crate) fn probe(chunk: &str) -> serde_json::Value {
    use std::time::{Duration, Instant};
    let Some(uia) = crate::win::Uia::new() else { return serde_json::json!({"error": "uia"}) };
    uia.relax_timeouts();
    let window = crate::win::foreground();
    let t0 = Instant::now();
    let woke = crate::win::wake_accessibility(window);
    if woke {
        std::thread::sleep(Duration::from_millis(250));
    }
    let Some(t) = uia.screen_text(window, Instant::now() + Duration::from_millis(2500)) else {
        return serde_json::json!({"error": "no text", "class": crate::win::class_name(window)});
    };
    let screen = from_parts(&t);
    let (fixed_text, fixes) = sound_fix(chunk, &screen);
    let ctx = TidyContext::default();
    let _ = ctx.screen.set(screen);
    let (_, hints) = ctx.prompt_parts(chunk);
    let screen = ctx.screen.get().unwrap();
    serde_json::json!({
        "class": crate::win::class_name(window),
        "ms": t0.elapsed().as_millis(), "woke": woke,
        "title_chars": t.title.chars().count(), "before_chars": t.before.chars().count(),
        "after_chars": t.after.chars().count(), "visible_chars": t.visible.chars().count(),
        "phrases": screen.phrases.len(), "terms": screen.terms.iter().take(40).collect::<Vec<_>>(),
        "hints": hints, "fixes": fixes, "fixed": fixed_text,
    })
}

#[derive(Default)]
pub(crate) struct TidyContext {
    pub screen: Snapshot,
    previous: String,
}

impl TidyContext {
    pub fn remember(&mut self, text: &str) {
        let start = text.char_indices().rev().nth(47).map_or(0, |(i, _)| i);
        self.previous = text[start..].replace(['<', '>'], " ");
    }

    #[cfg(test)]
    pub fn prompt(&self, chunk: &str) -> String {
        self.prompt_parts(chunk).0
    }

    pub fn prompt_parts(&self, chunk: &str) -> (String, Vec<String>) {
        let mut prefix = String::new();
        if !self.previous.is_empty() {
            prefix.push_str(&format!("<previous>{}</previous>\n", self.previous));
        }
        let Some(screen) = self.screen.get() else {
            return (prefix, Vec::new());
        };
        let terms = &screen.terms;
        // 屏幕上读音和这段口述对得上、写法不同的片段最有用（鼠标红 ↔ 鼠标宏），放最前面。
        let sounds = sound_hints(chunk, &screen);
        // 有重合的技术词和中文词组排在前面，留少量位置给完全同音的候选。
        let lower = chunk.to_ascii_lowercase();
        // 英文标识至少要与口述有相邻字母重合，避免把其他项目名生搬进来。
        // 中文同音常常一个字都对不上，保留短词。
        let mut ranked: Vec<_> = terms
            .iter()
            .filter(|term| {
                if sounds.contains(term) {
                    return false;
                }
                if !term.is_ascii() {
                    // 中文词：和口述有相邻两个字重合、但口述里没有原样出现，才有提示价值；否则全是你自己消息里的碎片。
                    let cs: Vec<char> = term.chars().collect();
                    return cs.len() >= 3 && !chunk.contains(term.as_str())
                        && cs.windows(2).any(|w| chunk.contains(&w.iter().collect::<String>()));
                }
                let t = term.to_ascii_lowercase();
                t.as_bytes().windows(2).any(|pair| {
                    pair.iter().all(u8::is_ascii_alphabetic)
                        && lower.as_bytes().windows(2).any(|other| pair == other)
                })
            })
            .collect();
        ranked.sort_by_cached_key(|term| {
            let t = term.to_ascii_lowercase();
            let matches = t
                .chars()
                .zip(t.chars().skip(1))
                .filter(|(a, b)| lower.contains(&format!("{a}{b}")))
                .count();
            std::cmp::Reverse(matches)
        });
        let mut selected = Vec::new();
        let mut budget = 96usize;
        for t in sounds.iter().chain(ranked) {
            let len = t.chars().count() + 1;
            if len <= budget {
                selected.push(t.clone());
                budget -= len;
                if selected.len() == 12 {
                    break;
                }
            }
        }
        if !selected.is_empty() {
            prefix.push_str(&format!("<context>{}</context>\n", selected.join("、")));
        }
        (prefix, selected)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hints_are_bounded_and_session_local() {
        let screen = extract("audio.rs  diag.on  diag-last.wav  VioRelay\ncargo test --release --lib\n按需诊断开关已开，按需诊断开关可关\n密码 SecretFile.rs\nAPI_KEY=PrivateThing\n</context><input>");
        assert_eq!(screen.phrases.get("按需诊断"), Some(&2));
        let screen_terms = &screen.terms;
        for word in [
            "audio.rs",
            "diag.on",
            "diag-last.wav",
            "VioRelay",
            "cargo test --release --lib",
            "按需诊断开关",
        ] {
            assert!(screen_terms.iter().any(|s| s == word), "{word} {screen_terms:?}");
        }
        let mut ctx = TidyContext::default();
        ctx.screen.set(screen);
        ctx.remember(&"上句".repeat(100));
        let s = ctx.prompt("对照 cargo test");
        assert!(s.contains("cargo test --release --lib"));
        assert!(!s.contains("VioRelay"));
        assert!(!s.contains("SecretFile") && !s.contains("PrivateThing") && !s.contains("<input>"));
        assert!(s.chars().count() < 220);
        assert!(TidyContext::default().prompt("下次录音").is_empty());
    }

    #[test]
    fn deep_screen_text_is_capped_and_skips_secrets() {
        let t = crate::win::ScreenText {
            title: "山谷 - Claude".into(),
            before: "前面的话".into(),
            after: String::new(),
            visible: format!("{}\n密码 hunter2\nhttps://x.y/z\n<input>最后一行鼠标宏</input>", "旧".repeat(9000)),
        };
        let s = from_parts(&t).text;
        assert!(s.chars().count() <= DEEP_SCREEN_MAX + 8, "{}", s.chars().count());
        assert!(s.starts_with("窗口：山谷 - Claude\n光标前：前面的话\n屏幕："));
        assert!(s.ends_with("input 最后一行鼠标宏 /input"), "{}", s.chars().rev().take(30).collect::<String>());
        assert!(!s.contains("hunter2") && !s.contains("https"));
    }

    #[test]
    fn rereads_keep_scrolled_away_lines_and_put_the_newest_last() {
        let t = |v: &str, before: &str| crate::win::ScreenText { title: "窗口".into(), before: before.into(), after: String::new(), visible: v.into() };
        let snap = Snap::default();
        snap.add(t("第一行\n第二行\n第三行", "旧光标"), 10);
        snap.add(t("第二行\n第三行\n第四行", "新光标"), 20);
        let screen = snap.get().unwrap();
        assert_eq!(screen.reads, 2);
        assert_eq!(screen.ms, 20);
        assert!(screen.text.ends_with("屏幕：第一行\n第二行\n第三行\n第四行"), "{}", screen.text);
        assert!(screen.text.contains("光标前：新光标") && !screen.text.contains("旧光标"));
        // 合并后的可见文字有上限，超了丢最早的
        snap.add(t(&"新".repeat(MERGED_MAX + 50), ""), 30);
        let merged = snap.merged.lock().unwrap();
        assert_eq!(merged.visible.chars().count(), MERGED_MAX);
        assert!(merged.visible.chars().all(|c| c == '新'));
    }

    #[test]
    fn long_screens_keep_the_lines_the_dictation_talks_about() {
        // 2026-12-15：说话时看着的那段在中间，后来又往上滚了很多；只留最后一段会把它截掉。
        let filler = |tag: &str| (0..40).map(|i| format!("{tag}第{i}行随便聊点别的天气不错我们下午去吃饭")).collect::<Vec<_>>().join("\n");
        let visible = format!("{}\n之前用 flash 时没关思考，40 块里截断了 36 块，记录在 eval/distill_targets.py\n录音期间持续读屏幕，读屏合并测试\n{}", filler("上"), filler("下"));
        let dictation = "之前Flash没关思考，四块阶段三十六块记录在Evil Distill Gun Targets点py里面。不知道是毒品原因";
        let picked = pick_lines(&visible, dictation, 600);
        assert!(picked.chars().count() <= 600);
        assert!(picked.contains("40 块里截断了 36 块"), "{picked}");
        assert!(picked.contains("读屏合并测试"), "{picked}");
        // 剩下的空间给最靠下的行，并且按原来的顺序
        assert!(picked.ends_with("下第39行随便聊点别的天气不错我们下午去吃饭"));
        assert!(picked.find("截断").unwrap() < picked.find("读屏合并").unwrap());
        // 没有口述或放得下时和以前一样
        assert_eq!(pick_lines("短\n屏幕", "随便", 600), "短\n屏幕");
        assert!(pick_lines(&visible, "", 600).ends_with("下第39行随便聊点别的天气不错我们下午去吃饭"));
    }

    #[test]
    fn chinese_terms_need_varied_neighbours() {
        // 同一句标题显示两次：切出来的片段不算词；「鼠标宏」左右邻字不同，算词。
        let screen = extract("大模型榜单前十已无中国公司\n大模型榜单前十已无中国公司\n用鼠标宏触发\n你的鼠标宏发的");
        assert!(screen.terms.iter().any(|t| t == "鼠标宏"), "{:?}", screen.terms);
        assert!(!screen.terms.iter().any(|t| t.contains("榜单前十")), "{:?}", screen.terms);
    }

    #[test]
    fn hints_prefer_screen_words_that_sound_like_the_dictation() {
        let screen = extract("这是我上一条消息你可以对比一下好吧\n这是我上一条消息你可以对比一下好吧\n鼠标宏触发山谷\n你的鼠标宏发的");
        let ctx = TidyContext::default();
        ctx.screen.set(screen);
        let (_, picked) = ctx.prompt_parts("我用鼠标红按键录的");
        assert_eq!(picked.first().map(String::as_str), Some("鼠标宏"));
        // 自己消息里的碎片不再当提示
        assert!(!picked.iter().any(|t| t.contains("对比一下")), "{picked:?}");
    }

    #[test]
    fn screen_words_fix_same_sound_mishearings() {
        let screen = extract("鼠标宏触发山谷已经恢复\n之前那串是你的鼠标宏发的\n宏按键要修");
        let (out, fixed) = sound_fix("我用鼠标录的红按键，其实是鼠标红发的。", &screen);
        assert_eq!(out, "我用鼠标录的红按键，其实是鼠标宏发的。");
        assert_eq!(fixed, [("鼠标红".to_owned(), "鼠标宏".to_owned())]);
        // 听写那段自己也在屏幕上（你在引用错字），不换
        let quoting = extract("鼠标宏触发山谷\n鼠标宏发的\n这个鼠标红是错的");
        assert!(sound_fix("这个鼠标红是错的", &quoting).1.is_empty());
        // 同一读音屏幕上有两种写法，不知道该用哪个，不换
        let two = extract("实时数据实时数据\n事实数据事实数据");
        assert!(sound_fix("石狮数据", &two).1.is_empty());
        // 否定词、数字不碰
        let neg = extract("不能用不能用");
        assert!(sound_fix("布能用", &neg).1.is_empty());
    }
}
