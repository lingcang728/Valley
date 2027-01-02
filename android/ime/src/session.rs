//! 一次正在进行的拼写：输入码、已经选定的前半截、候选。

use crate::decoder::{Books, Candidate, Decoder, Key, Part, Tune};
use crate::english::English;
use crate::learned::Learned;
use crate::lexicon::Lexicon;
use std::collections::HashMap;
use std::path::PathBuf;

pub struct Session {
    lex: Lexicon,
    user: Learned,
    dec: Decoder,
    /// 用户按的：数字、在拼音栏定了的字母、分隔符 `'`。
    input: String,
    /// 已经选了字的前半截，和各自占的输入码长度。
    fixed: Vec<(Vec<Part>, usize)>,
    candidates: Vec<Candidate>,
    /// 用户在首选那句里换过词：换到第几个词为止是定了的。
    pinned: usize,
    commit: String,
    /// 词 → 对应的表情。
    emoji: HashMap<String, Vec<String>>,
    pub english: English,
    /// 刚上屏的最后两个词，联想下一个用。
    last: Vec<Part>,
}

/// 选过的词连起来不超过这么多音节，就当一个新词记住。
const PHRASE: usize = 6;

/// 首选里某一段词的换法：第 [from] 到 [to] 个词换成 [parts]。
pub struct Swap {
    pub from: usize,
    pub to: usize,
    pub parts: Vec<Part>,
}

impl Swap {
    pub fn text(&self) -> String {
        self.parts.iter().map(|p| p.text.as_str()).collect()
    }
}

/// 换词时，左右各给几个连邻居一起重切的；前面先放几个不动邻居的。
const NEAR: usize = 2;
const SAME: usize = 5;

/// 一次最多带出几个表情。
const EMOJI: usize = 2;

impl Session {
    pub fn open(lexicon: Lexicon, learned: Option<PathBuf>, tune: Tune) -> Self {
        let ids: HashMap<&str, u16> = lexicon.syllables.iter().enumerate().rev().map(|(i, s)| (s.as_str(), i as u16)).collect();
        let user = Learned::open(learned, &ids);
        Self {
            user,
            lex: lexicon,
            dec: Decoder::new(tune),
            input: String::new(),
            fixed: Vec::new(),
            candidates: Vec::new(),
            pinned: 0,
            commit: String::new(),
            emoji: HashMap::new(),
            english: English::default(),
            last: Vec::new(),
        }
    }

    /// 雾凇的表：一行一个词，制表符后面是词本身和它的表情。
    pub fn set_emoji(&mut self, table: &str) {
        self.emoji = table
            .lines()
            .filter_map(|l| l.split_once('\t'))
            .map(|(w, all)| (w.to_string(), all.split(' ').filter(|e| *e != w && !e.is_empty()).take(EMOJI).map(str::to_string).collect()))
            .collect();
    }

    /// 个人词库里的词：配上读音，打字时也能直接出来。正在拼的不受影响，下一键起生效。
    pub fn lend(&mut self, words: &[&str]) {
        self.english.lend(words);
        let keys = self.lex.read(words);
        self.user.lend(words.iter().zip(keys).filter_map(|(w, k)| Some((w.to_string(), k?))).collect());
        let input = std::mem::take(&mut self.input);
        self.clear();
        self.set(&input);
    }

    pub fn input(&self) -> &str {
        &self.input
    }

    /// 还没选字的部分从输入码的第几个字符开始。
    pub fn open_at(&self) -> usize {
        self.fixed.iter().map(|f| f.1).sum()
    }

    pub fn fixed_text(&self) -> String {
        self.fixed.iter().flat_map(|f| &f.0).map(|p| p.text.as_str()).collect()
    }

    pub fn candidates(&self) -> &[Candidate] {
        &self.candidates
    }

    pub fn reading(&self, c: &Candidate) -> String {
        c.parts.iter().flat_map(|p| &p.reading).map(|&s| self.lex.syllables[s as usize].as_str()).collect::<Vec<_>>().join(" ")
    }

    pub fn take_commit(&mut self) -> String {
        std::mem::take(&mut self.commit)
    }

    pub fn clear(&mut self) {
        self.input.clear();
        self.fixed.clear();
        self.candidates.clear();
        self.pinned = 0;
        self.dec.reset();
    }

    /// 首选那一句由哪些词拼成。
    pub fn line(&self) -> &[Part] {
        self.candidates.first().filter(|c| c.keys == self.dec.len()).map_or(&[], |c| &c.parts)
    }

    /// 首选里第 [i] 个词能换成什么：先是同样这几个键的别的词，中间插几个和左右邻居连起来重切的（切错了位置时用）。
    pub fn swaps(&self, i: usize) -> Vec<Swap> {
        let line = self.line();
        let mut out: Vec<Swap> = Vec::new();
        if i >= line.len() {
            return out;
        }
        let books = Books { lex: &self.lex, user: &self.user };
        let part = |from: usize, to: usize, most: usize| -> Vec<Swap> {
            let start: usize = line[..from].iter().map(|p| p.keys).sum();
            let end = start + line[from..to].iter().map(|p| p.keys).sum::<usize>();
            let mut keys = self.dec.keys()[start..end].to_vec();
            keys[0].cut = false;
            let mut dec = Decoder::new(self.dec.tune);
            dec.set(&keys, &books);
            let now: String = line[from..to].iter().map(|p| p.text.as_str()).collect();
            // 打的是全拼，就不掺只对得上声母的（“就算”不会换成“监护权”）；这个词一个全拼的换法都没有才放进来。
            let whole = self.spelled(&line[from..to]);
            // 后面还有词，说明这一段的最后一个音节已经打完了。
            let list = dec.candidates(&books, to < line.len());
            let (full, rest): (Vec<_>, Vec<_>) = list.into_iter().filter(|c| c.keys == keys.len() && c.text() != now).partition(|c| !whole || self.spelled(&c.parts));
            (if full.is_empty() && to - from == 1 { rest } else { full }).into_iter().take(most).map(|c| Swap { from, to, parts: c.parts }).collect()
        };
        out.extend(part(i, i + 1, usize::MAX));
        let mut near = Vec::new();
        if i + 1 < line.len() {
            near.extend(part(i, i + 2, NEAR));
        }
        if i > 0 {
            near.extend(part(i - 1, i + 1, NEAR));
        }
        let at = out.len().min(SAME);
        out.splice(at..at, near);
        out
    }

    /// 每个音节都打全了。
    fn spelled(&self, parts: &[Part]) -> bool {
        parts.iter().all(|p| p.keys == p.reading.iter().map(|&r| self.lex.syllables[r as usize].len()).sum::<usize>())
    }

    /// 把首选里第 [i] 个词换成 [`Self::swaps`] 的第 [j] 个，别的词不动。
    pub fn swap(&mut self, i: usize, j: usize) {
        let Some(s) = self.swaps(i).into_iter().nth(j) else { return };
        let mut c = self.candidates.remove(0);
        self.pinned = (self.pinned + s.parts.len()).saturating_sub(s.to - s.from).max(s.from + s.parts.len());
        c.parts.splice(s.from..s.to, s.parts);
        let text = c.text();
        self.candidates.retain(|o| o.text() != text);
        self.candidates.insert(0, c);
    }

    /// 接下来 [keys] 个键在输入码里占几个字符（分隔符也算）。
    fn width(&self, mut keys: usize) -> usize {
        let mut used = 0;
        for b in self.input.bytes().skip(self.open_at()) {
            if keys == 0 && b != b'\'' {
                break;
            }
            keys -= (b != b'\'') as usize;
            used += 1;
        }
        used
    }

    pub fn set(&mut self, input: &str) {
        // 换过词又接着打：换到的地方为止算选定，后面的照常重算。
        if self.pinned > 0 && input != self.input {
            let parts = self.line()[..self.pinned].to_vec();
            let used = self.width(parts.iter().map(|p| p.keys).sum());
            self.fixed.push((parts, used));
            self.dec.reset();
        }
        let same = self.input.bytes().zip(input.bytes()).take_while(|(a, b)| a == b).count();
        let has_keys = |from: usize| input.bytes().skip(from).any(|c| c != b'\'');
        // 改到已经选了字的地方，或者后面删空了，就把那一截退回来重选。
        while !self.fixed.is_empty() && (self.open_at() > same || !has_keys(self.open_at())) {
            self.fixed.pop();
        }
        self.input = input.to_string();
        if !has_keys(0) {
            return self.clear();
        }
        self.refresh();
    }

    pub fn key(&mut self, c: char) {
        let next = format!("{}{c}", self.input);
        self.set(&next);
    }

    fn refresh(&mut self) {
        self.pinned = 0;
        let mut keys = Vec::new();
        let mut cut = false;
        for c in self.input.bytes().skip(self.open_at()) {
            if c == b'\'' {
                cut = true;
            } else {
                keys.push(Key { c, cut });
                cut = false;
            }
        }
        let books = Books { lex: &self.lex, user: &self.user };
        self.dec.set(&keys, &books);
        let list = self.dec.candidates(&books, cut);
        // 打完整个词才联想，只看最前面几个，免得表情满天飞。
        let all = self.dec.len();
        let mut left = EMOJI;
        self.candidates = Vec::with_capacity(list.len() + EMOJI);
        for (i, c) in list.into_iter().enumerate() {
            let faces = if i < 3 && c.keys == all && left > 0 { self.emoji.get(&c.text()) } else { None };
            let reading: Vec<u16> = c.parts.iter().flat_map(|p| p.reading.iter().copied()).collect();
            let keys = c.keys;
            self.candidates.push(c);
            for e in faces.into_iter().flatten().take(left) {
                left -= 1;
                self.candidates.push(Candidate { parts: vec![Part { text: e.clone(), reading: reading.clone(), keys }], keys });
            }
        }
    }

    /// 选第 [i] 个候选。键都用完了就整个上屏；[learn] 为假时不记。
    pub fn select(&mut self, i: usize, learn: bool) {
        let Some(c) = self.candidates.get(i).cloned() else { return };
        let from = self.open_at();
        let used = self.width(c.keys);
        self.fixed.push((c.parts, used));
        self.dec.reset();
        if from + used < self.input.len() {
            return self.refresh();
        }
        let parts: Vec<Part> = std::mem::take(&mut self.fixed).into_iter().flat_map(|f| f.0).collect();
        self.commit.extend(parts.iter().map(|p| p.text.as_str()));
        self.last = parts[parts.len().saturating_sub(2)..].to_vec();
        // 表情跟着词走，不当成词来记。
        if learn && !self.emoji.values().flatten().any(|e| parts.iter().any(|p| p.text == *e)) {
            self.learn(&parts);
        }
        self.clear();
    }

    pub fn set_loose(&mut self, level: u8) {
        self.lex.set_loose(level);
        self.dec.reset();
        self.refresh();
    }

    /// 刚上屏的词后面常接什么。先拿最后两个词连起来找，再只看最后一个词。
    pub fn next(&self, count: usize) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for from in 0..self.last.len() {
            let text: String = self.last[from..].iter().map(|p| p.text.as_str()).collect();
            let reading: Vec<u16> = self.last[from..].iter().flat_map(|p| p.reading.iter().copied()).collect();
            // 一个字后面什么都能接，猜了也没用。
            if text.chars().count() < 2 {
                continue;
            }
            for w in self.lex.after(&text, &reading, count) {
                if out.len() < count && !out.contains(&w) {
                    out.push(w);
                }
            }
        }
        out
    }

    fn key_of(&self, text: &str) -> Option<Vec<u16>> {
        let c = self.candidates.iter().find(|c| c.text() == text)?;
        Some(c.parts.iter().flat_map(|p| p.reading.iter().copied()).collect())
    }

    /// 候选里的 [text] 是不是用户选过才记住的。
    pub fn knows(&self, text: &str) -> bool {
        self.key_of(text).is_some_and(|k| self.user.knows(text, &k))
    }

    /// 忘掉候选里的 [text]，候选马上重排。词库里本来就有的词还在，只是不再靠前。
    pub fn forget(&mut self, text: &str) -> bool {
        let Some(key) = self.key_of(text) else { return false };
        let done = self.user.forget(text, &key, &self.lex.syllables);
        if done {
            self.dec.reset();
            self.refresh();
        }
        done
    }

    fn learn(&mut self, parts: &[Part]) {
        let one = parts.len() == 1;
        // 句子里夹着的单字不单独记，不然“的”“是”会越来越挡路。
        let mut list: Vec<(String, Vec<u16>)> = parts.iter().filter(|p| one || p.reading.len() > 1).map(|p| (p.text.clone(), p.reading.clone())).collect();
        let whole: Vec<u16> = parts.iter().flat_map(|p| p.reading.iter().copied()).collect();
        if !one && whole.len() <= PHRASE {
            list.push((parts.iter().map(|p| p.text.as_str()).collect(), whole));
        }
        self.user.record(&list, &self.lex.syllables);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pack::{pack, Entry};

    fn lexicon() -> Lexicon {
        let e = |t: &str, r: &str, w: f64| Entry { text: t.into(), reading: r.split(' ').map(str::to_string).collect(), weight: w };
        let zh = [
            e("你", "ni", 9e5), e("米", "mi", 5e4), e("好", "hao", 8e5), e("号", "hao", 3e5), e("你好", "ni hao", 4e5), e("我", "wo", 2e6),
            e("们", "men", 4e5), e("我们", "wo men", 9e5), e("今天", "jin tian", 5e5), e("天", "tian", 3e5), e("天气", "tian qi", 3e5),
            e("中国", "zhong guo", 6e5), e("中", "zhong", 3e5), e("国", "guo", 3e5), e("去", "qu", 6e5), e("先", "xian", 3e5), e("西安", "xi an", 2e5),
        ];
        Lexicon::from_vec(pack(&zh, &[e("app", "app", 300.0)])).unwrap()
    }

    fn typed(s: &mut Session, keys: &str) -> Vec<String> {
        s.clear();
        keys.chars().for_each(|c| s.key(c));
        s.candidates().iter().map(Candidate::text).collect()
    }

    fn new() -> Session {
        Session::open(lexicon(), None, Tune::default())
    }

    #[test]
    fn frequent_characters_do_not_split_full_pinyin_into_initials() {
        // 按正式词库的词频量级复现：23 可以是 ce，也可以是 a 加一个声母 d。
        let e = |t: &str, r: &str, weight| Entry { text: t.into(), reading: r.split(' ').map(str::to_string).collect(), weight };
        let entries = [
            e("啊", "a", 7.7e6), e("的", "de", 4.9e8), e("是", "shi", 5.7e7), e("一下", "yi xia", 5.1e6),
            e("测试", "ce shi", 1.04e6), e("测试一下", "ce shi yi xia", 1.5e4), e("我们", "wo men", 1.5e7),
            e("山谷", "shan gu", 3.1e4), e("上", "shang", 1.3e7), e("他", "ta", 1.45e7), e("输入法", "shu ru fa", 3.2e4),
        ];
        let mut s = Session::open(Lexicon::from_vec(pack(&entries, &[])).unwrap(), None, Tune::default());
        for (keys, word, count) in [("33", "的", 12), ("744", "是", 8), ("94942", "一下", 2), ("74264", "上", 3), ("82", "他", 3)] {
            for _ in 0..count {
                let i = typed(&mut s, keys).iter().position(|t| t == word).unwrap();
                s.select(i, true);
                assert_eq!(s.take_commit(), word);
            }
        }
        for (keys, want) in [("23744", "测试"), ("2374494942", "测试一下"), ("966362374494942", "我们测试一下"), ("7426487487832", "山谷输入法")] {
            assert_eq!(typed(&mut s, keys)[0], want);
        }
        assert_eq!(typed(&mut s, "a'de'shi'yi'xia")[0], "啊的是一下");
    }

    #[test]
    fn preferred_homophone_still_wins_inside_a_sentence() {
        let mut s = new();
        let i = typed(&mut s, "426").iter().position(|t| t == "号").unwrap();
        s.select(i, true);
        assert_eq!(typed(&mut s, "96426")[0], "我号");
        assert_eq!(typed(&mut s, "42696")[0], "号我");
    }

    #[test]
    fn words_sentences_initials_and_unfinished_syllables() {
        let mut s = new();
        for (keys, want) in [("64426", "你好"), ("966365468426842674", "我们今天天气"), ("94", "先"), ("6442", "你好"), ("277", "app"), ("9'4", "中国"), ("94'26", "西安"), ("ni'426", "你好")] {
            assert!(typed(&mut s, keys).iter().take(3).any(|c| c == want), "{keys}: {:?}", s.candidates().iter().map(Candidate::text).collect::<Vec<_>>());
        }
    }

    #[test]
    fn loose_sounds_only_when_asked_and_never_beat_the_right_one() {
        let mut s = new();
        // zong guo
        assert!(!typed(&mut s, "9664486").iter().any(|c| c == "中国"));
        s.set_loose(1);
        assert!(typed(&mut s, "9664486").iter().take(3).any(|c| c == "中国"));
        assert_eq!(typed(&mut s, "94664486")[0], "中国");
        s.set_loose(0);
        assert!(!typed(&mut s, "9664486").iter().any(|c| c == "中国"));
    }

    #[test]
    fn guesses_what_follows_the_last_word() {
        let e = |t: &str, r: &str, w: f64| Entry { text: t.into(), reading: r.split(' ').map(str::to_string).collect(), weight: w };
        let zh = [e("中国", "zhong guo", 6e5), e("中国人", "zhong guo ren", 3e5), e("中国银行", "zhong guo yin hang", 2e5), e("种果树", "zhong guo shu", 1e5)];
        let mut s = Session::open(Lexicon::from_vec(pack(&zh, &[])).unwrap(), None, Tune::default());
        typed(&mut s, "94664486");
        s.select(0, false);
        assert_eq!(s.next(6), ["人", "银行"]);
    }

    /// 逐键推进只是省事，结果必须和从头算一遍一样，包括中间退过格。
    #[test]
    fn incremental_equals_from_scratch() {
        let (mut a, mut b) = (new(), new());
        let keys = "96636546'8426842674";
        for n in (1..=keys.len()).chain((3..keys.len()).rev()).chain(4..=keys.len()) {
            a.set(&keys[..n]);
            b.clear();
            b.set(&keys[..n]);
            let list = |s: &Session| s.candidates().iter().map(|c| (c.text(), s.reading(c), c.keys)).collect::<Vec<_>>();
            assert_eq!(list(&a), list(&b), "{}", &keys[..n]);
        }
    }

    #[test]
    fn choosing_part_keeps_the_rest_and_backspace_reopens_it() {
        let mut s = new();
        let i = typed(&mut s, "966365468426").iter().position(|c| c == "我们").unwrap();
        s.select(i, false);
        assert_eq!((s.fixed_text().as_str(), s.open_at()), ("我们", 5));
        assert_eq!(s.candidates()[0].text(), "今天");
        s.set("96636");
        assert_eq!((s.fixed_text().as_str(), s.candidates()[0].text().as_str()), ("", "我们"));
        s.select(0, false);
        assert_eq!((s.take_commit().as_str(), s.input()), ("我们", ""));
    }

    #[test]
    fn remembers_choices_across_restarts_unless_told_not_to() {
        let file = std::env::temp_dir().join(format!("valley-ime-{}.tsv", std::process::id()));
        let _ = std::fs::remove_file(&file);
        let open = || Session::open(lexicon(), Some(file.clone()), Tune::default());
        let mut s = open();
        for learn in [false, true] {
            let i = typed(&mut s, "426").iter().position(|c| c == "号").unwrap();
            assert!(i > 0);
            s.select(i, learn);
        }
        assert_eq!(typed(&mut s, "426")[0], "号");
        assert_eq!(typed(&mut open(), "426")[0], "号");
        std::fs::remove_file(file).unwrap();
    }

    /// 忘掉一个词，别的记录一条不少，重启也不回来；词库自带的词和个人词库的词不受影响。
    #[test]
    fn forgets_one_word_for_good() {
        let file = std::env::temp_dir().join(format!("valley-ime-forget-{}.tsv", std::process::id()));
        let _ = std::fs::remove_file(&file);
        let open = || Session::open(lexicon(), Some(file.clone()), Tune::default());
        let mut s = open();
        for (keys, want) in [("426", "号"), ("426", "号"), ("64", "米"), ("96426", "我号")] {
            let i = typed(&mut s, keys).iter().position(|c| c == want).unwrap_or_else(|| panic!("{want}"));
            s.select(i, true);
        }
        let before = std::fs::read_to_string(&file).unwrap();
        typed(&mut s, "426");
        assert!(s.knows("号") && !s.knows("好") && !s.forget("好"));
        assert!(s.forget("号"));
        assert_eq!((s.candidates()[0].text().as_str(), s.knows("号")), ("好", false));
        let want: String = before.split_inclusive('\n').filter(|l| !l.starts_with("号\t")).collect();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), want);
        assert_eq!(typed(&mut open(), "426")[0], "好");
        assert!(typed(&mut open(), "96426").contains(&"我号".to_string()));

        s.lend(&["好天气"]);
        let i = typed(&mut s, "426842674").iter().position(|c| c == "好天气").unwrap();
        assert!(!s.knows("好天气"));
        s.select(i, true);
        typed(&mut s, "426842674");
        assert!(s.forget("好天气") && s.candidates().iter().any(|c| c.text() == "好天气"));
        std::fs::remove_file(file).unwrap();
    }

    #[test]
    fn lent_words_can_be_typed_and_taken_back() {
        let mut s = new();
        s.lend(&["好天气", "Garmin 我们", "没这字"]);
        assert!(typed(&mut s, "426842674").contains(&"好天气".to_string()));
        assert_eq!(typed(&mut s, "42764696636")[0], "Garmin 我们");
        s.lend(&[]);
        assert!(!typed(&mut s, "42764696636").contains(&"Garmin 我们".to_string()));
    }

    #[test]
    fn emoji_follow_their_word_and_are_not_learned() {
        let mut s = new();
        s.set_emoji("中国\t中国 🇨🇳\n");
        assert_eq!(typed(&mut s, "94664486")[..2], ["中国", "🇨🇳"]);
        s.select(1, true);
        assert_eq!(s.take_commit(), "🇨🇳");
        assert_eq!(typed(&mut s, "94664486")[0], "中国");
    }

    /// 整句只错一个词时只换它，前后不动；换完接着打，换过的不会变回去。
    #[test]
    fn swapping_one_word_keeps_the_rest() {
        let mut s = new();
        let line = |s: &Session| s.line().iter().map(|p| p.text.clone()).collect::<Vec<_>>();
        typed(&mut s, "96426");
        assert_eq!(line(&s), ["我", "好"]);
        let j = s.swaps(1).iter().position(|w| w.text() == "号").unwrap();
        s.swap(1, j);
        assert_eq!(line(&s), ["我", "号"]);
        s.set("9642696636");
        assert_eq!((s.fixed_text().as_str(), line(&s)), ("我号", vec!["我们".to_string()]));
        s.select(0, false);
        assert_eq!(s.take_commit(), "我号我们");

        // 同样几个键切法不同也能换；换完退格回到那一段就重新算。
        typed(&mut s, "789426");
        assert_eq!(line(&s), ["去", "先"]);
        let j = s.swaps(1).iter().position(|w| w.text() == "西安").unwrap();
        s.swap(1, j);
        assert_eq!(s.candidates()[0].text(), "去西安");
        s.set("78942");
        assert_eq!(s.fixed_text(), "");
        assert!(s.swaps(9).is_empty());
        // 打的是全拼，替换词里就没有只对得上声母的。
        typed(&mut s, "96426");
        assert_eq!(s.swaps(1).iter().map(Swap::text).collect::<Vec<_>>(), ["号"]);
    }

    #[test]
    fn odd_input_never_panics() {
        let mut s = new();
        for keys in ["", "'", "''6", "6'", "n4", "v", "99999999999999999999", "zhong'486'"] {
            s.set(keys);
            s.select(0, true);
            s.select(999, true);
        }
    }
}
