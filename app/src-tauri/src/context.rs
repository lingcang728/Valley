//! 只保留当前这次自然整理需要的候选词。原始窗口内容不进入会话和诊断报告。
use regex::Regex;
use std::collections::BTreeMap;
use std::sync::{Arc, OnceLock};

pub(crate) type Snapshot = Arc<OnceLock<Vec<String>>>;

pub(crate) fn capture(hwnd: isize) -> Snapshot {
    use std::sync::mpsc::{sync_channel, SyncSender};
    use std::sync::Weak;
    use std::time::{Duration, Instant};
    type Job = (isize, Instant, Weak<OnceLock<Vec<String>>>);
    // UIA 的跨进程调用可能卡住。最多一个工作线程、一个排队请求，录音和整理均不等待。
    static WORKER: OnceLock<SyncSender<Job>> = OnceLock::new();
    let worker = WORKER.get_or_init(|| {
        let (tx, rx) = sync_channel::<Job>(1);
        let _ = std::thread::Builder::new()
            .name("visible-terms".into())
            .spawn(move || {
                let Some(uia) = crate::win::Uia::new() else {
                    return;
                };
                for (window, deadline, sink) in rx {
                    if sink.strong_count() == 0 || Instant::now() >= deadline {
                        continue;
                    }
                    if let Some(text) = uia.visible_text(window, deadline) {
                        if let Some(result) = sink.upgrade() {
                            let _ = result.set(extract(&text));
                        }
                    }
                }
            });
        tx
    });
    let snapshot = Snapshot::default();
    let _ = worker.try_send((
        hwnd,
        Instant::now() + Duration::from_millis(500),
        Arc::downgrade(&snapshot),
    ));
    snapshot
}

pub(crate) fn extract(text: &str) -> Vec<String> {
    static SKIP: OnceLock<Regex> = OnceLock::new();
    static TOKEN: OnceLock<Regex> = OnceLock::new();
    let skip = SKIP.get_or_init(|| Regex::new(
        r"(?i)password|passwd|bearer|api[ _-]?key|token\s*[:=]|secret|private.key|sk-[a-z0-9]|密码|密钥|验证码|授权码|://|@"
    ).unwrap());
    let token = TOKEN.get_or_init(|| Regex::new(
        r"(?:cargo|pnpm|npm|tauri|git|python|rustup)(?: +(?:--?)?[a-zA-Z][a-zA-Z0-9_.-]*){1,5}|(?:--)?[a-zA-Z][a-zA-Z0-9_]*(?:[.-][a-zA-Z0-9_]+)*|[\p{Han}]{2,}"
    ).unwrap());
    let mut counts = BTreeMap::<String, usize>::new();
    for line in text.lines().filter(|s| !skip.is_match(s)) {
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
            } else {
                // 中文无空格，累计 2..6 字的重复片段。短标签也可单独作为候选。
                let chars: Vec<_> = word.chars().collect();
                if chars.len() <= 8 {
                    *counts.entry(word.into()).or_default() += 1;
                }
                for n in 2..=6 {
                    for span in chars.windows(n) {
                        *counts.entry(span.iter().collect()).or_default() += 1;
                    }
                }
            }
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
    terms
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
        let Some(terms) = self.screen.get() else {
            return (prefix, Vec::new());
        };
        // 有重合的技术词和中文词组排在前面，留少量位置给完全同音的候选。
        let lower = chunk.to_ascii_lowercase();
        // 英文标识至少要与口述有相邻字母重合，避免把其他项目名生搬进来。
        // 中文同音常常一个字都对不上，保留短词。
        let mut ranked: Vec<_> = terms
            .iter()
            .filter(|term| {
                if !term.is_ascii() {
                    return true;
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
        for t in ranked {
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
        for word in [
            "audio.rs",
            "diag.on",
            "diag-last.wav",
            "VioRelay",
            "cargo test --release --lib",
            "按需诊断开关",
        ] {
            assert!(screen.iter().any(|s| s == word), "{word} {screen:?}");
        }
        let mut ctx = TidyContext::default();
        ctx.screen.set(screen).unwrap();
        ctx.remember(&"上句".repeat(100));
        let s = ctx.prompt("对照 cargo test");
        assert!(s.contains("cargo test --release --lib"));
        assert!(!s.contains("VioRelay"));
        assert!(!s.contains("SecretFile") && !s.contains("PrivateThing") && !s.contains("<input>"));
        assert!(s.chars().count() < 220);
        assert!(TidyContext::default().prompt("下次录音").is_empty());
    }
}
