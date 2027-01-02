//! 长录音怎么切段、怎么切成一句一句带时间的。
use serde::{Deserialize, Serialize};

pub const RATE: usize = 16_000;
const FRAME: usize = RATE / 50;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Sentence {
    pub id: u32,
    /// 在录音里的起止毫秒。
    pub a: i64,
    pub b: i64,
    pub text: String,
}

/// 一段可以送去识别的声音。
pub struct Segment {
    /// 从录音开头算起第几个样本。
    pub at: usize,
    pub pcm: Vec<f32>,
    /// 整段都没人说话，不用识别。
    pub silent: bool,
}

/// 说话停顿的地方切开：短的等长一点的停顿，攒得久了就放宽，最长 28 秒。
/// 段越短，句子的时间越准。
#[derive(Default)]
pub struct Cutter {
    buf: Vec<f32>,
    dbs: Vec<f32>,
    at: usize,
}

const QUIET: f32 = -62.0;

impl Cutter {
    pub fn from(at: usize) -> Self {
        Self { at, ..Default::default() }
    }

    pub fn push(&mut self, pcm: &[f32]) {
        self.buf.extend_from_slice(pcm);
        while (self.dbs.len() + 1) * FRAME <= self.buf.len() {
            let i = self.dbs.len() * FRAME;
            let sq: f32 = self.buf[i..i + FRAME].iter().map(|v| v * v).sum::<f32>() / FRAME as f32;
            self.dbs.push(10.0 * sq.max(1e-12).log10());
        }
    }

    pub fn next(&mut self) -> Option<Segment> {
        let n = self.dbs.len();
        let sec = |s: f32| (s * 50.0) as usize;
        if n < sec(6.0) {
            return None;
        }
        let mut sorted = self.dbs.clone();
        sorted.sort_unstable_by(f32::total_cmp);
        let (floor, voice) = (sorted[n / 20], sorted[n * 19 / 20]);
        if voice < QUIET {
            return Some(self.take(n, true));
        }
        let limit = (floor + ((voice - floor) * 0.3).min(8.0)).max(-75.0);
        let need = if n < sec(14.0) { sec(0.5) } else { sec(0.24) };
        // 只在 4 秒以后找，别切出一堆碎段；取最后一处停顿，前面的话尽量放在一起。
        let mut end = n;
        for i in (sec(4.0)..n).rev() {
            if self.dbs[i] > limit {
                end = i;
            } else if end - i >= need {
                return Some(self.take(i + need / 2, false));
            }
        }
        if n < sec(28.0) {
            return None;
        }
        let from = n - sec(10.0);
        let at = (from..n - 8).min_by(|&a, &b| {
            let sum = |i: usize| self.dbs[i..i + 8].iter().sum::<f32>();
            sum(a).total_cmp(&sum(b))
        })?;
        Some(self.take(at + 4, false))
    }

    /// 录完了，剩下的全交出来。
    pub fn rest(&mut self) -> Option<Segment> {
        if self.buf.len() < RATE / 5 {
            return None;
        }
        let silent = self.dbs.iter().all(|&d| d < QUIET);
        let pcm = std::mem::take(&mut self.buf);
        self.dbs.clear();
        let at = self.at;
        self.at += pcm.len();
        Some(Segment { at, pcm, silent })
    }

    fn take(&mut self, frames: usize, silent: bool) -> Segment {
        let pcm: Vec<f32> = self.buf.drain(..frames * FRAME).collect();
        self.dbs.drain(..frames);
        let at = self.at;
        self.at += pcm.len();
        Segment { at, pcm, silent }
    }
}

pub fn ms(samples: usize) -> i64 {
    (samples as i64 * 1000) / RATE as i64
}

/// 一段识别结果拆成句子，时间按字数摊。太短的并进后一句。
pub fn sentences(text: &str, a: i64, b: i64, next_id: u32) -> Vec<Sentence> {
    let chars: Vec<char> = text.trim().chars().collect();
    if chars.is_empty() {
        return Vec::new();
    }
    let mut parts: Vec<String> = Vec::new();
    let mut now = String::new();
    for (i, &c) in chars.iter().enumerate() {
        now.push(c);
        let stop = match c {
            '。' | '！' | '？' | '；' | '!' | '?' | '\n' => true,
            '.' => chars.get(i + 1).is_none_or(|n| n.is_whitespace()),
            _ => false,
        };
        if stop && now.trim().chars().count() >= 6 {
            parts.push(std::mem::take(&mut now));
        }
    }
    if !now.trim().is_empty() {
        match parts.last_mut().filter(|_| now.trim().chars().count() < 6) {
            Some(last) => last.push_str(&now),
            None => parts.push(now),
        }
    }
    let total = parts.iter().map(|p| p.chars().count()).sum::<usize>().max(1) as i64;
    let mut done = 0i64;
    parts
        .into_iter()
        .enumerate()
        .map(|(i, p)| {
            let from = a + (b - a) * done / total;
            done += p.chars().count() as i64;
            Sentence { id: next_id + i as u32, a: from, b: a + (b - a) * done / total, text: p.trim().to_string() }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(secs: f32, level: f32) -> Vec<f32> {
        (0..(secs * RATE as f32) as usize).map(|i| (i as f32 * 0.2).sin() * level).collect()
    }

    #[test]
    fn cuts_at_pauses_and_loses_nothing() {
        let mut c = Cutter::default();
        let mut all = Vec::new();
        for s in [5.0, 3.0, 9.0, 40.0] {
            all.extend(tone(s, 0.3));
            all.extend(tone(0.8, 0.0005));
        }
        all.extend(tone(20.0, 0.00001));
        let mut got = Vec::new();
        for chunk in all.chunks(1600) {
            c.push(chunk);
            got.extend(c.next());
        }
        got.extend(c.rest());
        assert_eq!(got.iter().flat_map(|s| s.pcm.iter().copied()).collect::<Vec<_>>(), all);
        let mut at = 0;
        for s in &got {
            assert_eq!(s.at, at);
            at += s.pcm.len();
            assert!(s.pcm.len() <= 29 * RATE);
        }
        assert!(got.last().unwrap().silent);
        assert!(!got[0].silent);
    }

    #[test]
    fn sentences_cover_the_segment_in_order() {
        let s = sentences("好。我们先看第一个问题。价格是 3.5 元，对吧？嗯", 1000, 11_000, 7);
        assert_eq!(s.iter().map(|x| x.text.as_str()).collect::<Vec<_>>(), ["好。我们先看第一个问题。", "价格是 3.5 元，对吧？嗯"]);
        assert_eq!((s[0].id, s[0].a, s[1].b), (7, 1000, 11_000));
        assert_eq!(s[0].b, s[1].a);
    }
}
