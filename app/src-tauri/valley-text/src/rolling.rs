//! 边说边整理：说话途中把已经识别出来的前文先发云端整理好，停麦后只整理最后几句。
//! 末尾几句像在更正前文（「刚才说错了」「第二点不要了」）时整段重整，不拿提前整理的那份去拼。
//! 对照脚本是 `eval/inc_ab.py`。

use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::sync::OnceLock;

use regex::Regex;

use crate::pipeline;
use crate::polish::{self, ApiUsage, DeepApi, PolishOutcome, PolishStyle};
use crate::text;

/// 新定稿的字不到这么多就先攒着，不为一两句话多发一次请求。
const STEP: usize = 30;

/// 一次整理要用的东西。
#[derive(Clone)]
pub struct Ask {
    pub api: DeepApi,
    pub faithful: String,
    pub hits: Vec<String>,
    pub terms: Vec<String>,
    pub screen: String,
    pub style: PolishStyle,
}

struct Head {
    /// 忠实成品里已经整理过的前缀。
    src: String,
    text: String,
}

type Step = (Option<Head>, Option<ApiUsage>);

#[derive(Default)]
pub struct Rolling {
    head: Option<Head>,
    style: PolishStyle,
    flight: Option<Receiver<Step>>,
    spent: Option<ApiUsage>,
}

/// 这几句是不是在回头改、撤回或统领前文。宁可多判：判中只是退回整段整理。
pub fn looks_back(tail: &str) -> bool {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new("(说|讲|搞|记|弄|写|念)错|不对|不是这|改成|改到|改为|换成|换到|改回|不改|不要了|不用了|不做了|不需要了|先不|取消|撤回|撤销|收回|删掉|删除|去掉|更正|纠正|应该是|而不是|刚才|刚刚|刚说|前面|上面|之前说|第.{1,2}[点条个]|算了|总之|综上|整体|(?i:\\b(actually|i mean|instead|scratch that|sorry|never ?mind|correction|wait|cancel|forget|earlier)\\b)").unwrap()
    })
    .is_match(tail)
}

/// 可以先整理的前缀长度（字节）：到倒数第二个句末为止。最后一句可能还没说完，留给下一次。
fn settled(faithful: &str) -> usize {
    let ends = |c: char| matches!(c, '。' | '？' | '！' | '\n');
    let mut stops = faithful.char_indices().filter(|&(_, c)| ends(c)).map(|(i, c)| i + c.len_utf8());
    let last = stops.next_back().unwrap_or(0);
    let tail = faithful[last..].trim();
    if tail.is_empty() { stops.next_back().unwrap_or(0) } else { last }
}

fn join(done: &str, tail: &str) -> String {
    let done = done.trim_end();
    let rest = tail.trim_start_matches([' ', '\n']);
    let numbered = rest.split_once(". ").is_some_and(|(n, _)| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()));
    if rest.is_empty() {
        return done.into();
    }
    let gap = if tail.starts_with("\n\n") {
        "\n\n"
    } else if tail.starts_with('\n') || numbered {
        "\n"
    } else if done.ends_with(|c: char| c.is_ascii()) && rest.starts_with(|c: char| c.is_ascii_alphanumeric()) {
        " "
    } else {
        ""
    };
    format!("{done}{gap}{rest}")
}

fn add(total: &mut Option<ApiUsage>, more: Option<ApiUsage>) {
    let Some(m) = more else { return };
    match total {
        None => *total = Some(m),
        Some(t) => {
            t.prompt += m.prompt;
            t.hit += m.hit;
            t.miss += m.miss;
            t.completion += m.completion;
            t.cost_yuan = t.cost_yuan.zip(m.cost_yuan).map(|(a, b)| a + b);
            t.peak |= m.peak;
        }
    }
}

/// 整理 `ask`：前缀已经有稿子就只整理后面的，否则整段来。
fn run(ask: &Ask, head: Option<&Head>) -> (PolishOutcome, Option<ApiUsage>) {
    let tail = head.and_then(|h| ask.faithful.strip_prefix(h.src.as_str()).map(|t| (h, t)));
    let Some((h, tail)) = tail.filter(|(_, t)| !looks_back(t)) else {
        return pipeline::deep_styled(&ask.api, &ask.faithful, &ask.hits, &ask.terms, &ask.screen, ask.style);
    };
    let (mut out, usage) = polish::run_deep_after(&ask.api, &h.text, tail, &ask.hits, &ask.terms, &ask.screen, ask.style);
    out.text = text::normalize_punct(&join(&h.text, &out.text));
    if out.used_fallback {
        out.note = "最后几句没整理成，先给你原话".into();
    }
    (out, usage)
}

impl Rolling {
    fn collect(&mut self) {
        let Some(rx) = &self.flight else { return };
        match rx.try_recv() {
            Ok((head, usage)) => {
                add(&mut self.spent, usage);
                if head.is_some() {
                    self.head = head;
                }
                self.flight = None;
            }
            Err(TryRecvError::Disconnected) => self.flight = None,
            Err(TryRecvError::Empty) => {}
        }
    }

    /// 上一次提前整理还没回来时返回 false，调用方稍后再试。
    pub fn idle(&mut self) -> bool {
        self.collect();
        self.flight.is_none()
    }

    /// 又识别出一段：把新定稿的句子放到后台整理，不阻塞。
    pub fn advance(&mut self, mut ask: Ask) {
        if !self.idle() || !ask.api.ready() || ask.style == PolishStyle::Faithful {
            return;
        }
        ask.faithful.truncate(settled(&ask.faithful));
        let head = self.head.take().filter(|h| self.style == ask.style && ask.faithful.starts_with(&h.src));
        let fresh = ask.faithful[head.as_ref().map_or(0, |h| h.src.len())..].chars().count();
        self.style = ask.style;
        if fresh < STEP {
            self.head = head;
            return;
        }
        let (tx, rx) = mpsc::channel();
        // 新的没回来之前，旧的那份照样能用。
        self.head = head.as_ref().map(|h| Head { src: h.src.clone(), text: h.text.clone() });
        self.flight = Some(rx);
        let _ = std::thread::Builder::new().name("polish-ahead".into()).spawn(move || {
            let (out, usage) = run(&ask, head.as_ref());
            let next = (!out.used_fallback).then_some(Head { src: ask.faithful, text: out.text });
            let _ = tx.send((next, usage));
        });
    }

    /// 停麦后的整理。没赶上的提前整理直接不要，不等它。
    pub fn finish(mut self, ask: &Ask) -> (PolishOutcome, Option<ApiUsage>) {
        self.collect();
        let head = self.head.take().filter(|_| self.style == ask.style);
        let (out, usage) = run(ask, head.as_ref());
        add(&mut self.spent, usage);
        (out, self.spent)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_last_sentence_is_never_settled() {
        assert_eq!(settled("还没有句号"), 0);
        assert_eq!(settled("只有一句。"), 0);
        assert_eq!(&"第一句。第二句。"[..settled("第一句。第二句。")], "第一句。");
        assert_eq!(&"第一句。第二句没完"[..settled("第一句。第二句没完")], "第一句。");
    }

    #[test]
    fn corrections_go_back_to_the_whole_text() {
        for s in ["不对，周三不行，改成周四", "第二点不要了", "预算我刚才讲错了", "Actually, make it Friday"] {
            assert!(looks_back(s), "{s}");
        }
        for s in ["另外文档也补一下，不要只写中文。", "然后发给设计看看。", "Please send it to the team."] {
            assert!(!looks_back(s), "{s}");
        }
    }

    #[test]
    fn joined_parts_keep_lists_and_spaces() {
        assert_eq!(join("1. 登录\n2. 导出", "3. 日志"), "1. 登录\n2. 导出\n3. 日志");
        assert_eq!(join("前一段。", "\n\n后一段。"), "前一段。\n\n后一段。");
        assert_eq!(join("Done.", "Next one."), "Done. Next one.");
        assert_eq!(join("好。", ""), "好。");
        assert_eq!(join("版本是", "2.0"), "版本是2.0");
    }

    /// 本地假接口：整段请求和只带末段的请求回不同的话，能看出走了哪条路。
    fn server() -> (String, std::sync::Arc<std::sync::Mutex<Vec<bool>>>) {
        use std::io::{Read, Write};
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", l.local_addr().unwrap());
        let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let log = seen.clone();
        std::thread::spawn(move || {
            for s in l.incoming() {
                let mut s = s.unwrap();
                let mut buf = Vec::new();
                let mut chunk = [0u8; 8192];
                loop {
                    let n = s.read(&mut chunk).unwrap();
                    buf.extend_from_slice(&chunk[..n]);
                    let t = String::from_utf8_lossy(&buf);
                    let Some((head, _)) = t.split_once("\r\n\r\n") else { continue };
                    let len: usize = head.lines().find_map(|l| l.to_lowercase().strip_prefix("content-length:").map(|v| v.trim().parse().unwrap())).unwrap();
                    if buf.len() >= head.len() + 4 + len || n == 0 {
                        break;
                    }
                }
                let start = buf.windows(4).position(|w| w == b"\r\n\r\n").unwrap() + 4;
                let v: serde_json::Value = serde_json::from_slice(&buf[start..]).unwrap();
                let user = v["messages"].as_array().unwrap().last().unwrap()["content"].as_str().unwrap().to_string();
                log.lock().unwrap().push(user.contains("<done>"));
                let said = user.rsplit_once("<input>").unwrap().1.trim_end_matches("</input>").to_string();
                let body = serde_json::json!({"model":"m","choices":[{"finish_reason":"stop","message":{"content":format!("<output>{said}</output>")}}],"usage":{"prompt_tokens":10,"completion_tokens":2}}).to_string();
                let _ = write!(s, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
            }
        });
        (base, seen)
    }

    fn ask(base: &str, faithful: &str) -> Ask {
        Ask {
            api: DeepApi { base: base.into(), key: "k".into(), model: "m".into() },
            faithful: faithful.into(),
            hits: vec![],
            terms: vec![],
            screen: String::new(),
            style: PolishStyle::General,
        }
    }

    #[test]
    fn only_the_tail_is_sent_after_the_mic_stops() {
        const HEAD: &str = "我们今天把登录页面的样式重新整理了一遍，顺便把按钮的颜色也统一成了新的绿色。";
        let (base, seen) = server();
        for (tail, by_tail) in [("然后明天上午发给设计那边看看效果。", true), ("刚才说错了，按钮的颜色先保持原来那样。", false)] {
            seen.lock().unwrap().clear();
            let mut r = Rolling::default();
            r.advance(ask(&base, &format!("{HEAD}还有一句。")));
            while !r.idle() {
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            let all = format!("{HEAD}{tail}");
            let (out, usage) = r.finish(&ask(&base, &all));
            assert_eq!(out.text, all);
            assert_eq!(*seen.lock().unwrap(), [false, by_tail]);
            assert_eq!(usage.unwrap().prompt, 20, "两次请求的用量都要算");
        }
        // 前文后来变了（词典刚加载完之类），旧稿不能拿来拼。
        seen.lock().unwrap().clear();
        let mut r = Rolling::default();
        r.advance(ask(&base, &format!("{HEAD}还有一句。")));
        while !r.idle() {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let changed = HEAD.replace("登录", "注册");
        assert_eq!(r.finish(&ask(&base, &changed)).0.text, changed);
        assert_eq!(*seen.lock().unwrap(), [false, false]);
    }
}
