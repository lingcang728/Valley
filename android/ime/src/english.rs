//! 英文 26 键的补全：打几个字母，给出最可能的整词；打错一个键也认。

use std::collections::HashMap;

/// 打的时候多半省掉撇号，补全负责补回来。
pub const CONTRACTIONS: [&str; 28] = [
    "don't", "can't", "I'm", "it's", "that's", "didn't", "doesn't", "isn't", "wasn't", "won't", "you're", "I've", "I'll", "they're", "we've", "couldn't", "wouldn't",
    "shouldn't", "haven't", "hasn't", "aren't", "weren't", "what's", "there's", "let's", "he's", "she's", "you've",
];

/// 找词只看字母：大小写、撇号、连字符都不计较。
pub fn key(word: &str) -> String {
    word.chars().filter(char::is_ascii_alphabetic).map(|c| c.to_ascii_lowercase()).collect()
}

struct Word {
    key: String,
    text: String,
    weight: f32,
}

#[derive(Default)]
pub struct English {
    /// 按 [`Word::key`] 排好。
    words: Vec<Word>,
    lent: Vec<Word>,
}

/// 个人词库里的词：排在常见词一档。
const LENT: f32 = 200_000.0;

const ROWS: [&str; 3] = ["qwertyuiop", "asdfghjkl", "zxcvbnm"];

/// 键盘上挨着的两个键。
fn near(a: u8, b: u8) -> bool {
    let at = |c: u8| ROWS.iter().enumerate().find_map(|(y, r)| r.bytes().position(|x| x == c).map(|x| (x as f32 + y as f32 * 0.5, y as f32)));
    let (Some(a), Some(b)) = (at(a), at(b)) else { return false };
    (a.0 - b.0).abs() <= 1.0 && (a.1 - b.1).abs() <= 1.0
}

impl English {
    /// 一行一个词：词、词频。
    pub fn load(&mut self, table: &str) {
        self.words = table.lines().filter_map(|l| l.split_once('\t')).map(|(t, w)| Word { key: key(t), text: t.to_string(), weight: w.parse().unwrap_or(1.0) }).collect();
        self.words.sort_by(|a, b| a.key.cmp(&b.key));
    }

    pub fn lend(&mut self, words: &[&str]) {
        self.lent = words.iter().filter(|w| w.len() > 1 && w.bytes().all(|c| c.is_ascii_graphic()) && w.as_bytes()[0].is_ascii_alphabetic()).map(|w| Word { key: key(w), text: w.to_string(), weight: LENT }).collect();
    }

    fn starting<'a>(&'a self, head: &'a str) -> impl Iterator<Item = &'a Word> + 'a {
        let from = self.words.partition_point(|w| w.key.as_str() < head);
        self.words[from..].iter().take_while(move |w| w.key.starts_with(head)).chain(self.lent.iter().filter(move |w| w.key.starts_with(head)))
    }

    /// [typed] 是光标前正在打的词。和它一模一样的不给。
    pub fn complete(&self, typed: &str, count: usize) -> Vec<String> {
        let head = key(typed);
        if head.is_empty() {
            return Vec::new();
        }
        let mut best: HashMap<String, f32> = HashMap::new();
        let mut offer = |w: &Word, cost: f32| {
            let text = dress(&w.text, typed);
            let score = (w.weight + 1.0).ln() - cost;
            best.entry(text).and_modify(|s| *s = s.max(score)).or_insert(score);
        };
        for w in self.starting(&head) {
            // 正好打完的（dont → don't）排最前；还差得多的往后让一点。
            offer(w, if w.key == head { -8.0 } else { (w.key.len() - head.len()) as f32 * 0.15 });
        }
        // 已经是个词就不猜打错；太短的猜不准。
        let known = self.starting(&head).any(|w| w.key == head);
        if head.len() >= 4 && !known {
            for (fixed, cost) in slips(&head) {
                for w in self.starting(&fixed) {
                    offer(w, cost + (w.key.len() - fixed.len()) as f32 * 1.2);
                }
            }
        }
        best.remove(typed);
        let mut list: Vec<(String, f32)> = best.into_iter().collect();
        list.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        list.into_iter().take(count).map(|w| w.0).collect()
    }
}

/// 差一下能变成 [s] 的写法：相邻两下打反、按到旁边的键、多打、漏打。第一个字母当它是对的。
fn slips(s: &str) -> Vec<(String, f32)> {
    let b = s.as_bytes();
    let mut out = Vec::new();
    let mut add = |v: Vec<u8>, cost: f32| out.push((String::from_utf8(v).unwrap_or_default(), cost));
    for i in 1..b.len() {
        if i + 1 < b.len() && b[i] != b[i + 1] {
            let mut v = b.to_vec();
            v.swap(i, i + 1);
            add(v, 4.0);
        }
        let mut v = b.to_vec();
        v.remove(i);
        add(v, if b[i] == b[i - 1] { 4.0 } else { 6.0 });
        for c in b'a'..=b'z' {
            if near(c, b[i]) && c != b[i] {
                let mut v = b.to_vec();
                v[i] = c;
                add(v, 5.0);
            }
            let mut v = b.to_vec();
            v.insert(i, c);
            add(v, if c == b[i - 1] || c == b[i] { 4.0 } else { 6.0 });
        }
    }
    out
}

/// 大小写跟着用户打的走；词本来就有大写的（iPhone、I'm）不动。
fn dress(text: &str, typed: &str) -> String {
    if text.bytes().any(|c| c.is_ascii_uppercase()) {
        return text.to_string();
    }
    let mut letters = typed.bytes().filter(u8::is_ascii_alphabetic);
    if !letters.next().is_some_and(|c| c.is_ascii_uppercase()) {
        return text.to_string();
    }
    let rest: Vec<u8> = letters.collect();
    if !rest.is_empty() && rest.iter().all(u8::is_ascii_uppercase) {
        return text.to_ascii_uppercase();
    }
    text[..1].to_ascii_uppercase() + &text[1..]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn completes_fixes_one_slip_and_keeps_case() {
        let mut e = English::default();
        e.load("hello\t2928\nhelp\t28896\nheld\t21121\nhe\t500000\niPhone\t10\ndon't\t60000\nbecause\t90000\nthe\t4000000\n");
        e.lend(&["Garmin", "山谷", "GPT-5"]);
        let first = |s: &str| e.complete(s, 8).first().cloned().unwrap_or_default();
        assert_eq!(e.complete("hel", 8), ["help", "held", "hello"]);
        for (typed, want) in [("Hel", "Help"), ("HEL", "HELP"), ("iph", "iPhone"), ("dont", "don't"), ("becuase", "because"), ("becayse", "because"), ("becasue", "because"), ("helllo", "hello"), ("gar", "Garmin"), ("gp", "GPT-5")] {
            assert_eq!(first(typed), want, "{typed}");
        }
        assert!(!e.complete("help", 8).contains(&"help".to_string()));
        for odd in ["", "'", "-", "zzzzzzzzzz"] {
            assert!(e.complete(odd, 8).is_empty(), "{odd}");
        }
    }
}
