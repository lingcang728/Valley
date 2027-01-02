//! 逐键往前推的解码：每个位置记着“正在匹配的词”和“拼到这里最好的句子”。
//! 多按一键只算新位置，退格只截掉末尾，和已经拼了多长无关。

use crate::learned::Learned;
use crate::lexicon::Lexicon;
use std::collections::HashSet;

const NONE: u32 = u32::MAX;
/// 最长的音节（zhuang）6 个键；英文词当一个音节，放宽到 12。
const SPAN: usize = 12;
/// 简拼一个键能代表上百个音节，每个起点只留最有希望的这么多。
const KEEP_FIRST: usize = 200;
const KEEP_REST: usize = 32;
/// 只用掉开头几个键的词，每种长度最多给几个。更偏的单独打，或者在句子里点那个词换。
const HEADS: usize = 12;

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Key {
    /// 数字是没定读音的键，字母是在拼音栏定了的。
    pub c: u8,
    /// 前面有分隔符：音节必须从这里开始。
    pub cut: bool,
}

/// 各种扣分，都是对数概率。
#[derive(Clone, Copy, Debug)]
pub struct Tune {
    /// 句子里每多一个词。
    pub word: f32,
    /// 单字词另扣。
    pub single: f32,
    /// 只打声母的每个音节。
    pub initial: f32,
    /// 最后一个音节还没打完。
    pub open: f32,
}

impl Default for Tune {
    fn default() -> Self {
        Self { word: -4.0, single: 0.0, initial: -3.0, open: -3.0 }
    }
}

#[derive(Clone, Copy)]
struct Act {
    start: u16,
    initials: u8,
    node: u32,
    user: u32,
    trail: u32,
}

#[derive(Clone, Copy)]
enum Word {
    Dict(u32),
    User(u32, u32),
}

#[derive(Clone, Copy)]
struct Step {
    score: f32,
    start: u16,
    trail: u32,
    word: Word,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Part {
    pub text: String,
    pub reading: Vec<u16>,
    /// 占了几个键。
    pub keys: usize,
}

#[derive(Clone, Debug)]
pub struct Candidate {
    pub parts: Vec<Part>,
    /// 用掉了前几个键。
    pub keys: usize,
}

impl Candidate {
    pub fn text(&self) -> String {
        self.parts.iter().map(|p| p.text.as_str()).collect()
    }
}

struct Final {
    start: u16,
    trail: u32,
    last: Option<u16>,
    node: u32,
    user: u32,
    cost: f32,
}

#[derive(Default)]
pub struct Decoder {
    pub(crate) tune: Tune,
    keys: Vec<Key>,
    acts: Vec<Vec<Act>>,
    best: Vec<Option<Step>>,
    /// 音节和它前一个音节在这里的位置，串起来就是读音。
    trail: Vec<(u16, u32)>,
    marks: Vec<usize>,
}

pub struct Books<'a> {
    pub lex: &'a Lexicon,
    pub user: &'a Learned,
}

impl Books<'_> {
    /// 选过的词：至少当它是个常用词，选得越多越靠前。
    fn learned(&self, node: u32, text: &str, n: f32) -> f32 {
        let known = if node == NONE { None } else { self.lex.words(node).find(|&w| self.lex.text(w) == text).map(|w| self.lex.score(w)) };
        known.unwrap_or(-12.0).max(-12.0) + 2.0 + n.ln()
    }

    /// 拼句时先选同音词，再给切分打分。独立候选走 all，仍按完整的个人偏好排。
    fn top(&self, node: u32, user: u32) -> Option<(f32, Word)> {
        let dict = if node == NONE { None } else { self.lex.words(node).next().map(|w| (self.lex.score(w), Word::Dict(w))) };
        let mine = if user == NONE {
            None
        } else {
            self.user.words(user).iter().enumerate().map(|(i, (t, n))| (self.learned(node, t, *n), Word::User(user, i as u32))).max_by(|a, b| a.0.total_cmp(&b.0))
        };
        match (dict, mine) {
            (Some((base, _)), Some((score, word))) if score >= base => {
                // 选过「的」「是」只改变同音字顺序，不能让 23 比起 ce 更容易拆成 a + d。
                // 词组仍可影响切分，但学习加分最多抵消词频损失，不能靠多切一段赚分。
                let ceiling = if self.text(word).chars().nth(1).is_none() { base } else { base.max(0.0) };
                Some((score.min(ceiling), word))
            }
            (Some(a), Some(_)) => Some(a),
            (a, b) => a.or(b),
        }
    }

    fn text(&self, w: Word) -> &str {
        match w {
            Word::Dict(w) => self.lex.text(w),
            Word::User(n, i) => &self.user.words(n)[i as usize].0,
        }
    }
}

impl Decoder {
    pub fn new(tune: Tune) -> Self {
        Self { tune, ..Self::default() }
    }

    pub fn reset(&mut self) {
        *self = Self::new(self.tune);
    }

    pub fn len(&self) -> usize {
        self.keys.len()
    }

    pub fn keys(&self) -> &[Key] {
        &self.keys
    }

    pub fn is_empty(&self) -> bool {
        self.keys.is_empty()
    }

    /// 换成 [keys]：和原来相同的开头不重算。
    pub fn set(&mut self, keys: &[Key], books: &Books) {
        if self.acts.is_empty() {
            self.acts.push(Vec::new());
            self.best.push(None);
            self.marks.push(0);
        }
        let same = self.keys.iter().zip(keys).take_while(|(a, b)| a == b).count();
        self.keys.truncate(same);
        self.acts.truncate(same + 1);
        self.best.truncate(same + 1);
        self.marks.truncate(same + 1);
        self.trail.truncate(self.marks[same]);
        for &k in &keys[same..] {
            self.push(k, books);
        }
    }

    /// 一段键的内部有没有分隔符。
    fn whole(&self, from: usize, to: usize) -> bool {
        !self.keys[from + 1..to].iter().any(|k| k.cut)
    }

    fn sources(&self, at: usize) -> impl Iterator<Item = Act> + '_ {
        let root = Act { start: at as u16, initials: 0, node: 0, user: 0, trail: NONE };
        self.acts[at].iter().copied().chain((at == 0 || self.best[at].is_some()).then_some(root))
    }

    fn push(&mut self, key: Key, b: &Books) {
        self.keys.push(key);
        let n = self.keys.len();
        let codes: Vec<u8> = self.keys.iter().map(|k| k.c).collect();
        // (来处, 音节, 去处)
        let mut fresh: Vec<(Act, u16)> = Vec::new();
        for from in n.saturating_sub(SPAN)..n {
            if !self.whole(from, n) {
                continue;
            }
            let span = &codes[from..n];
            let exact = b.lex.exact(span);
            let loose = b.lex.loosely(span);
            let heads = if span.len() <= 2 { b.lex.initials(span) } else { Vec::new() };
            if exact.is_empty() && heads.is_empty() && loose.is_empty() {
                continue;
            }
            for a in self.sources(from) {
                for &id in &exact {
                    if let Some(next) = grow(a, id, b) {
                        fresh.push((next, id));
                    }
                }
                if a.initials > 7 {
                    continue;
                }
                // 模糊音和只打声母一样扣分：打对的总排在前面。
                for &id in loose.iter().filter(|id| !exact.contains(id)) {
                    if let Some(next) = grow(a, id, b) {
                        fresh.push((Act { initials: a.initials + 1, ..next }, id));
                    }
                }
                for ids in &heads {
                    let more = Act { initials: a.initials + 1, ..a };
                    if a.node != NONE {
                        for c in b.lex.children_in(a.node, ids) {
                            let id = b.lex.syllable(c);
                            let user = if a.user == NONE { NONE } else { b.user.child(a.user, id).unwrap_or(NONE) };
                            fresh.push((Act { node: c, user, ..more }, id));
                        }
                    }
                    if a.user != NONE {
                        for (id, u) in b.user.children(a.user, ids) {
                            if a.node == NONE || b.lex.children_in(a.node, &(id..id + 1)).is_empty() {
                                fresh.push((Act { node: NONE, user: u, ..more }, id));
                            }
                        }
                    }
                }
            }
        }

        // 简拼的分支每个起点只留最有希望的一些；全拼的本来就不多，都留。
        let hope = |a: &Act| if a.user != NONE { 0.0 } else { b.lex.best(a.node) + self.tune.initial * a.initials as f32 };
        let (mut kept, loose): (Vec<_>, Vec<_>) = fresh.into_iter().partition(|(a, _)| a.initials == 0);
        let mut by: Vec<Vec<(f32, Act, u16)>> = vec![Vec::new(); n];
        for (a, id) in loose {
            by[a.start as usize].push((hope(&a), a, id));
        }
        for (start, mut list) in by.into_iter().enumerate() {
            let keep = if start == 0 { KEEP_FIRST } else { KEEP_REST };
            if list.len() > keep {
                list.select_nth_unstable_by(keep, |x, y| y.0.total_cmp(&x.0));
                list.truncate(keep);
            }
            kept.extend(list.into_iter().map(|(_, a, id)| (a, id)));
        }

        let mut best: Option<Step> = None;
        let mut acts = Vec::with_capacity(kept.len());
        for (mut a, id) in kept {
            self.trail.push((id, a.trail));
            a.trail = self.trail.len() as u32 - 1;
            acts.push(a);
            let Some((score, word)) = b.top(a.node, a.user) else { continue };
            let score = score + self.before(a.start) + self.price(a.trail) + self.tune.initial * a.initials as f32;
            if best.is_none_or(|x| score > x.score) {
                best = Some(Step { score, start: a.start, trail: a.trail, word });
            }
        }
        self.acts.push(acts);
        self.best.push(best);
        self.marks.push(self.trail.len());
    }

    fn before(&self, start: u16) -> f32 {
        if start == 0 { 0.0 } else { self.best[start as usize].map_or(f32::NEG_INFINITY, |s| s.score) }
    }

    /// 句子里用上这个词要扣多少。
    fn price(&self, trail: u32) -> f32 {
        self.tune.word + if trail == NONE || self.trail[trail as usize].1 == NONE { self.tune.single } else { 0.0 }
    }

    fn reading(&self, trail: u32, last: Option<u16>) -> Vec<u16> {
        let mut out: Vec<u16> = last.into_iter().collect();
        let mut at = trail;
        while at != NONE {
            let (id, up) = self.trail[at as usize];
            out.push(id);
            at = up;
        }
        out.reverse();
        out
    }

    /// 所有能正好用完全部键的收尾，包括最后一个音节没打完的。
    fn finals(&self, b: &Books, closed: bool) -> Vec<Final> {
        let n = self.keys.len();
        let mut out: Vec<Final> = self.acts[n]
            .iter()
            .map(|a| Final { start: a.start, trail: a.trail, last: None, node: a.node, user: a.user, cost: self.tune.initial * a.initials as f32 })
            .collect();
        if closed {
            return out;
        }
        let codes: Vec<u8> = self.keys.iter().map(|k| k.c).collect();
        for from in n.saturating_sub(SPAN)..n.saturating_sub(1) {
            if !self.whole(from, n) {
                continue;
            }
            let ids = b.lex.unfinished(&codes[from..n]);
            if ids.is_empty() {
                continue;
            }
            for a in self.sources(from) {
                for &id in &ids {
                    let Some(g) = grow(a, id, b) else { continue };
                    out.push(Final { start: a.start, trail: a.trail, last: Some(id), node: g.node, user: g.user, cost: self.tune.open + self.tune.initial * a.initials as f32 });
                }
            }
        }
        out
    }

    fn path(&self, start: u16, b: &Books) -> Vec<Part> {
        let mut out = Vec::new();
        let mut at = start as usize;
        while at > 0 {
            let Some(s) = self.best[at] else { break };
            out.push(Part { text: b.text(s.word).to_string(), reading: self.reading(s.trail, None), keys: at - s.start as usize });
            at = s.start as usize;
        }
        out.reverse();
        out
    }

    /// 候选：先是用完全部键的词和整句，再是整句的头一个词，然后从长到短。[closed] 是末尾打了分隔符。
    pub fn candidates(&self, b: &Books, closed: bool) -> Vec<Candidate> {
        let n = self.keys.len();
        if n == 0 {
            return Vec::new();
        }
        let finals = self.finals(b, closed);
        let mut whole: Vec<(f32, &Final, Word)> = Vec::new();
        let mut lines: Vec<(f32, &Final, Word)> = Vec::new();
        for f in &finals {
            if f.start == 0 {
                self.all(f.node, f.user, b, |s, w| whole.push((s + f.cost + self.tune.word, f, w)));
            } else if let Some((s, w)) = b.top(f.node, f.user) {
                let one = if f.trail == NONE { self.tune.single } else if f.last.is_none() { self.price(f.trail) - self.tune.word } else { 0.0 };
                lines.push((s + f.cost + self.before(f.start) + self.tune.word + one, f, w));
            }
        }
        whole.sort_by(|a, b| b.0.total_cmp(&a.0));
        lines.sort_by(|a, b| b.0.total_cmp(&a.0));
        let many = if whole.len() < 3 { 3 } else { 1 };

        let mut seen: HashSet<String> = HashSet::new();
        let mut out: Vec<Candidate> = Vec::new();
        let mut lines = lines.into_iter().filter(|l| l.0.is_finite()).map(|(s, f, w)| {
            let mut parts = self.path(f.start, b);
            parts.push(Part { text: b.text(w).to_string(), reading: self.reading(f.trail, f.last), keys: n - f.start as usize });
            (s, parts)
        });
        let mut put = |parts: Vec<Part>, keys: usize, out: &mut Vec<Candidate>| {
            let c = Candidate { parts, keys };
            let fresh = seen.insert(c.text());
            if fresh {
                out.push(c);
            }
            fresh
        };
        let mut said = 0;
        let mut head = None;
        let mut line = lines.next();
        for (s, f, w) in whole {
            while let Some((_, parts)) = line.take_if(|l| said < many && l.0 > s) {
                head.get_or_insert_with(|| parts[0].clone());
                said += put(parts, n, &mut out) as usize;
                line = lines.next();
            }
            put(vec![Part { text: b.text(w).to_string(), reading: self.reading(f.trail, f.last), keys: n }], n, &mut out);
        }
        while let Some((_, parts)) = line.take_if(|_| said < many) {
            head.get_or_insert_with(|| parts[0].clone());
            said += put(parts, n, &mut out) as usize;
            line = lines.next();
        }

        // 整句的头一个词就是简拼，才给简拼的前缀；不然“哦脱离……”也会冒出“曼陀罗花”。
        let loose = self.best[n].is_none_or(|s| self.clipped(&s));
        for at in (1..n).rev() {
            let mut list: Vec<(f32, &Act, Word)> = Vec::new();
            for a in self.acts[at].iter().filter(|a| a.start == 0 && (a.initials == 0 || loose)) {
                self.all(a.node, a.user, b, |s, w| list.push((s + self.tune.initial * a.initials as f32, a, w)));
            }
            list.sort_by(|a, b| b.0.total_cmp(&a.0));
            for (_, a, w) in list.into_iter().take(HEADS) {
                put(vec![Part { text: b.text(w).to_string(), reading: self.reading(a.trail, None), keys: at }], at, &mut out);
            }
        }
        // 整句的头一个词提到前缀的最前面：整句不对时，多半先选它。
        if let Some(head) = head {
            let whole = out.iter().take_while(|c| c.keys == n).count();
            if let Some(i) = out.iter().position(|c| c.keys < n && c.parts[0] == head) {
                out[whole..=i].rotate_right(1);
            }
        }
        out
    }

    /// 最好的整句里，头一个词是不是只打了声母。
    fn clipped(&self, s: &Step) -> bool {
        let mut s = *s;
        while let Some(up) = (s.start > 0).then(|| self.best[s.start as usize]).flatten() {
            s = up;
        }
        self.acts.iter().flatten().any(|a| a.trail == s.trail && a.initials > 0)
    }

    fn all(&self, node: u32, user: u32, b: &Books, mut f: impl FnMut(f32, Word)) {
        if node != NONE {
            for w in b.lex.words(node) {
                f(b.lex.score(w), Word::Dict(w));
            }
        }
        if user != NONE {
            for (i, (t, n)) in b.user.words(user).iter().enumerate() {
                f(b.learned(node, t, *n), Word::User(user, i as u32));
            }
        }
    }
}

fn grow(a: Act, id: u16, b: &Books) -> Option<Act> {
    let node = if a.node == NONE { NONE } else { b.lex.children_in(a.node, &(id..id + 1)).next().unwrap_or(NONE) };
    let user = if a.user == NONE { NONE } else { b.user.child(a.user, id).unwrap_or(NONE) };
    (node != NONE || user != NONE).then_some(Act { node, user, ..a })
}
