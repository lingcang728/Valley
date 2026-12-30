//! 一次正在进行的拼写：输入码、已经选定的前半截、候选。

use crate::decoder::{Books, Candidate, Decoder, Key, Part, Tune};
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
    commit: String,
    /// 词 → 对应的表情。
    emoji: HashMap<String, Vec<String>>,
}

/// 选过的词连起来不超过这么多音节，就当一个新词记住。
const PHRASE: usize = 6;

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
            commit: String::new(),
            emoji: HashMap::new(),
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
        self.dec.reset();
    }

    pub fn set(&mut self, input: &str) {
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
                self.candidates.push(Candidate { parts: vec![Part { text: e.clone(), reading: reading.clone() }], keys });
            }
        }
    }

    /// 选第 [i] 个候选。键都用完了就整个上屏；[learn] 为假时不记。
    pub fn select(&mut self, i: usize, learn: bool) {
        let Some(c) = self.candidates.get(i).cloned() else { return };
        let from = self.open_at();
        let mut left = c.keys;
        let mut used = 0;
        for b in self.input.bytes().skip(from) {
            if left == 0 && b != b'\'' {
                break;
            }
            left -= (b != b'\'') as usize;
            used += 1;
        }
        self.fixed.push((c.parts, used));
        self.dec.reset();
        if from + used < self.input.len() {
            return self.refresh();
        }
        let parts: Vec<Part> = std::mem::take(&mut self.fixed).into_iter().flat_map(|f| f.0).collect();
        self.commit.extend(parts.iter().map(|p| p.text.as_str()));
        // 表情跟着词走，不当成词来记。
        if learn && !self.emoji.values().flatten().any(|e| parts.iter().any(|p| p.text == *e)) {
            self.learn(&parts);
        }
        self.clear();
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
    fn words_sentences_initials_and_unfinished_syllables() {
        let mut s = new();
        for (keys, want) in [("64426", "你好"), ("966365468426842674", "我们今天天气"), ("94", "先"), ("6442", "你好"), ("277", "app"), ("9'4", "中国"), ("94'26", "西安"), ("ni'426", "你好")] {
            assert!(typed(&mut s, keys).iter().take(3).any(|c| c == want), "{keys}: {:?}", s.candidates().iter().map(Candidate::text).collect::<Vec<_>>());
        }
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
