//! 词库文件：一棵按音节分叉的树。电脑上用 `pack` 编好，手机上直接映射进来读，不占应用自己的内存。
//!
//! 树按层排，所以一个节点的孩子、一个节点的词都是连着的一段，存开头就够了。

use std::collections::HashMap;
use std::ops::Range;

pub const MAGIC: &[u8; 8] = b"VIME0001";
pub const NODE: usize = 12;
pub const WORD: usize = 6;
/// 权重存成 ln(w + 1) 的这么多倍，正好放进 u16。
pub const SCALE: f32 = 3000.0;
/// 词频总量的量级，减掉它的对数就是概率。
const TOTAL: f32 = 18.42;

pub fn digit(c: u8) -> u8 {
    b"22233344455566677778889999"[(c - b'a') as usize]
}

enum Bytes {
    #[allow(dead_code)]
    Owned(Vec<u8>),
    #[cfg(target_os = "android")]
    Mapped(&'static [u8]),
}

pub struct Lexicon {
    bytes: Bytes,
    nodes: usize,
    words: usize,
    text: usize,
    pub syllables: Vec<String>,
    /// 前这么多个是拼音，后面是整个当一个音节的英文词。
    pub pinyin: usize,
    /// 数字串 → 正好拼成它的音节。
    exact: HashMap<Vec<u8>, Vec<u16>>,
    /// 数字串 → 以它开头、还没拼完的音节。
    open: HashMap<Vec<u8>, Vec<u16>>,
    /// 声母（z、zh 这样）→ 编号连着的一段音节。
    initials: HashMap<Vec<u8>, Range<u16>>,
    /// 模糊音：按错的拼法的数字串 → 本来的音节和那个错的拼法。没开就是空的。
    loose: HashMap<Vec<u8>, Vec<(u16, String)>>,
}

/// 分不清的声母、韵母，按 [`Lexicon::set_loose`] 的档位一档一档加。
const HEADS: [(&str, &str, u8); 10] = [
    ("zh", "z", 1), ("ch", "c", 1), ("sh", "s", 1), ("z", "zh", 1), ("c", "ch", 1), ("s", "sh", 1),
    ("n", "l", 3), ("l", "n", 3), ("f", "h", 3), ("h", "f", 3),
];
const TAILS: [(&str, &str, u8); 6] = [("ang", "an", 2), ("eng", "en", 2), ("ing", "in", 2), ("an", "ang", 2), ("en", "eng", 2), ("in", "ing", 2)];

impl Lexicon {
    pub fn open(path: &std::path::Path) -> std::io::Result<Self> {
        #[cfg(target_os = "android")]
        {
            use std::os::fd::AsRawFd;
            let file = std::fs::File::open(path)?;
            let len = file.metadata()?.len() as usize;
            // 词库开着就一直用到进程结束，不解除映射。
            let at = unsafe { libc::mmap(std::ptr::null_mut(), len, libc::PROT_READ, libc::MAP_SHARED, file.as_raw_fd(), 0) };
            if at == libc::MAP_FAILED {
                return Err(std::io::Error::last_os_error());
            }
            Self::parse(Bytes::Mapped(unsafe { std::slice::from_raw_parts(at as *const u8, len) }))
        }
        #[cfg(not(target_os = "android"))]
        Self::from_vec(std::fs::read(path)?)
    }

    pub fn from_vec(v: Vec<u8>) -> std::io::Result<Self> {
        Self::parse(Bytes::Owned(v))
    }

    fn parse(bytes: Bytes) -> std::io::Result<Self> {
        let bad = || std::io::Error::new(std::io::ErrorKind::InvalidData, "词库文件不对");
        let b = match &bytes {
            Bytes::Owned(v) => &v[..],
            #[cfg(target_os = "android")]
            Bytes::Mapped(m) => m,
        };
        if b.len() < 24 || &b[..8] != MAGIC {
            return Err(bad());
        }
        let n = |i: usize| u32::from_le_bytes(b[8 + i * 4..12 + i * 4].try_into().unwrap()) as usize;
        let (total, pinyin, node_count, word_count) = (n(0), n(1), n(2), n(3));
        let mut at = 24;
        let mut syllables = Vec::with_capacity(total);
        for _ in 0..total {
            let len = *b.get(at).ok_or_else(bad)? as usize;
            syllables.push(String::from_utf8(b.get(at + 1..at + 1 + len).ok_or_else(bad)?.to_vec()).map_err(|_| bad())?);
            at += 1 + len;
        }
        let nodes = at;
        let words = nodes + (node_count + 1) * NODE;
        let text = words + (word_count + 1) * WORD;
        if b.len() < text {
            return Err(bad());
        }
        let mut exact: HashMap<Vec<u8>, Vec<u16>> = HashMap::new();
        let mut open: HashMap<Vec<u8>, Vec<u16>> = HashMap::new();
        let mut initials: HashMap<Vec<u8>, Range<u16>> = HashMap::new();
        for (id, s) in syllables.iter().enumerate() {
            let id = id as u16;
            let code: Vec<u8> = s.bytes().map(digit).collect();
            let english = id as usize >= pinyin;
            for k in if english { 4 } else { 2 }..code.len() {
                open.entry(code[..k].to_vec()).or_default().push(id);
            }
            exact.entry(code).or_default().push(id);
            if english {
                continue;
            }
            let mut mark = |head: &[u8]| {
                let r = initials.entry(head.to_vec()).or_insert(id..id);
                r.end = id + 1;
            };
            mark(&s.as_bytes()[..1]);
            if s.len() > 1 && s.as_bytes()[1] == b'h' {
                mark(&s.as_bytes()[..2]);
            }
        }
        Ok(Self { bytes, nodes, words, text, syllables, pinyin, exact, open, initials, loose: HashMap::new() })
    }

    /// 0 关，1 平翘舌，2 再加前后鼻音，3 再加 n/l、f/h。
    pub fn set_loose(&mut self, level: u8) {
        self.loose.clear();
        for (id, s) in self.syllables[..self.pinyin].iter().enumerate() {
            let mut heads = vec![s.clone()];
            for (from, to, n) in HEADS {
                // z 开头的 zh 不算，那是上面一行的事。
                if n <= level && s.strip_prefix(from).is_some_and(|r| from.len() == 2 || !r.starts_with('h')) {
                    heads.push(format!("{to}{}", &s[from.len()..]));
                }
            }
            for h in &heads {
                let mut all = vec![h.clone()];
                all.extend(TAILS.iter().filter(|(from, _, n)| *n <= level && h.ends_with(from)).map(|(from, to, _)| format!("{}{to}", &h[..h.len() - from.len()])));
                for v in all.into_iter().filter(|v| v != s) {
                    self.loose.entry(v.bytes().map(digit).collect()).or_default().push((id as u16, v));
                }
            }
        }
    }

    /// 按模糊音能当成哪些音节。
    pub fn loosely(&self, keys: &[u8]) -> Vec<u16> {
        if self.loose.is_empty() {
            return Vec::new();
        }
        let code: Vec<u8> = keys.iter().map(|&k| if k.is_ascii_digit() { k } else { digit(k) }).collect();
        let Some(list) = self.loose.get(&code) else { return Vec::new() };
        let mut out: Vec<u16> = list.iter().filter(|(_, v)| v.bytes().zip(keys).all(|(c, &k)| k == c || k == digit(c))).map(|(id, _)| *id).collect();
        out.sort_unstable();
        out.dedup();
        out
    }

    /// 读作 [reading] 的 [word] 后面常接什么：词库里以它开头的更长的词，去掉它本身。
    pub fn after(&self, word: &str, reading: &[u16], count: usize) -> Vec<String> {
        let mut at = 0;
        for &id in reading {
            match self.children_in(at, &(id..id + 1)).next() {
                Some(n) => at = n,
                None => return Vec::new(),
            }
        }
        // 先看得分最高的那一支；往下最多再看四个音节，走几百步就停。
        let mut open: Vec<(f32, u32, usize)> = self.children(at).map(|c| (self.best(c), c, 1)).collect();
        let mut found: Vec<(f32, String)> = Vec::new();
        for _ in 0..600 {
            let Some(i) = (0..open.len()).max_by(|&a, &b| open[a].0.total_cmp(&open[b].0)) else { break };
            let (best, n, deep) = open.swap_remove(i);
            found.sort_by(|a, b| b.0.total_cmp(&a.0));
            if found.len() >= count && found[count - 1].0 >= best {
                break;
            }
            for w in self.words(n) {
                if let Some(rest) = self.text(w).strip_prefix(word).filter(|r| !r.is_empty()) {
                    if !found.iter().any(|f| f.1 == rest) {
                        found.push((self.score(w), rest.to_string()));
                    }
                }
            }
            if deep < 4 {
                open.extend(self.children(n).map(|c| (self.best(c), c, deep + 1)));
            }
        }
        found.sort_by(|a, b| b.0.total_cmp(&a.0));
        found.into_iter().take(count).map(|f| f.1).collect()
    }

    /// 词库里没有的英文名（个人词库给的），整个当一个音节补进来。
    pub fn coin(&mut self, word: &str) -> u16 {
        if let Some(i) = self.syllables.iter().skip(self.pinyin).position(|s| s == word) {
            return (self.pinyin + i) as u16;
        }
        let id = self.syllables.len() as u16;
        let code: Vec<u8> = word.bytes().map(digit).collect();
        for k in 4..code.len() {
            self.open.entry(code[..k].to_vec()).or_default().push(id);
        }
        self.exact.entry(code).or_default().push(id);
        self.syllables.push(word.to_string());
        id
    }

    /// 给没有注音的词配上读音：拿词库里认得的最长一截一截拼。整棵树走一遍，词多词少一样快。
    pub fn read(&mut self, texts: &[&str]) -> Vec<Option<Vec<u16>>> {
        const LONG: usize = 4;
        let mut parts: HashMap<String, (f32, Vec<u16>)> = HashMap::new();
        for t in texts {
            let c: Vec<char> = t.chars().collect();
            for i in 0..c.len() {
                for j in i + 1..=c.len().min(i + LONG) {
                    if c[i..j].iter().all(|c| !c.is_ascii()) {
                        parts.insert(c[i..j].iter().collect(), (f32::NEG_INFINITY, Vec::new()));
                    }
                }
            }
        }
        let mut todo: Vec<(u32, Vec<u16>)> = vec![(0, Vec::new())];
        while let Some((node, path)) = todo.pop() {
            for w in self.words(node) {
                if let Some(p) = parts.get_mut(self.text(w)) {
                    if self.score(w) > p.0 {
                        *p = (self.score(w), path.clone());
                    }
                }
            }
            if path.len() < LONG {
                todo.extend(self.children(node).filter(|&c| (self.syllable(c) as usize) < self.pinyin).map(|c| (c, [&path[..], &[self.syllable(c)]].concat())));
            }
        }
        let mut one = |t: &str| {
            let c: Vec<char> = t.chars().filter(|c| !c.is_whitespace()).collect();
            let (mut out, mut i) = (Vec::new(), 0);
            while i < c.len() {
                let latin: String = c[i..].iter().take_while(|c| c.is_ascii_alphabetic()).map(|c| c.to_ascii_lowercase()).collect();
                if !latin.is_empty() {
                    if latin.len() > 12 {
                        return None;
                    }
                    i += latin.len();
                    out.push(self.coin(&latin));
                    continue;
                }
                let (n, key) = (1..=LONG.min(c.len() - i)).rev().find_map(|n| {
                    let p = parts.get(&c[i..i + n].iter().collect::<String>())?;
                    (!p.1.is_empty()).then(|| (n, p.1.clone()))
                })?;
                out.extend(key);
                i += n;
            }
            (!out.is_empty()).then_some(out)
        };
        texts.iter().map(|t| one(t)).collect()
    }

    fn b(&self) -> &[u8] {
        match &self.bytes {
            Bytes::Owned(v) => v,
            #[cfg(target_os = "android")]
            Bytes::Mapped(m) => m,
        }
    }

    fn u16(&self, at: usize) -> u16 {
        let b = self.b();
        u16::from_le_bytes([b[at], b[at + 1]])
    }

    fn u32(&self, at: usize) -> u32 {
        u32::from_le_bytes(self.b()[at..at + 4].try_into().unwrap())
    }

    pub fn syllable(&self, node: u32) -> u16 {
        self.u16(self.nodes + node as usize * NODE)
    }

    /// 这个节点往下所有词里最高的得分。
    pub fn best(&self, node: u32) -> f32 {
        self.u16(self.nodes + node as usize * NODE + 2) as f32 / SCALE - TOTAL
    }

    pub fn children(&self, node: u32) -> Range<u32> {
        let at = self.nodes + node as usize * NODE + 4;
        self.u32(at)..self.u32(at + NODE)
    }

    /// 按得分从高到低。
    pub fn words(&self, node: u32) -> Range<u32> {
        let at = self.nodes + node as usize * NODE + 8;
        self.u32(at)..self.u32(at + NODE)
    }

    pub fn score(&self, word: u32) -> f32 {
        self.u16(self.words + word as usize * WORD + 4) as f32 / SCALE - TOTAL
    }

    pub fn text(&self, word: u32) -> &str {
        let at = self.words + word as usize * WORD;
        let (from, to) = (self.u32(at) as usize, self.u32(at + WORD) as usize);
        std::str::from_utf8(&self.b()[self.text + from..self.text + to]).unwrap_or("")
    }

    /// 孩子里音节编号落在 [ids] 的那一段。
    pub fn children_in(&self, node: u32, ids: &Range<u16>) -> Range<u32> {
        let r = self.children(node);
        let find = |id: u16| {
            let (mut lo, mut hi) = (r.start, r.end);
            while lo < hi {
                let mid = (lo + hi) / 2;
                if self.syllable(mid) < id { lo = mid + 1 } else { hi = mid }
            }
            lo
        };
        let from = find(ids.start);
        from..if ids.len() == 1 { from + (from < r.end && self.syllable(from) == ids.start) as u32 } else { find(ids.end) }
    }

    fn fits(&self, id: u16, keys: &[u8]) -> bool {
        self.syllables[id as usize].bytes().zip(keys).all(|(c, &k)| k == c || k == digit(c))
    }

    fn pick(&self, from: &HashMap<Vec<u8>, Vec<u16>>, keys: &[u8]) -> Vec<u16> {
        let code: Vec<u8> = keys.iter().map(|&k| if k.is_ascii_digit() { k } else { digit(k) }).collect();
        let Some(ids) = from.get(&code) else { return Vec::new() };
        ids.iter().copied().filter(|&id| self.fits(id, keys)).collect()
    }

    /// 正好拼成 [keys] 的音节。[keys] 里数字是没定读音的键，字母是定了的。
    pub fn exact(&self, keys: &[u8]) -> Vec<u16> {
        self.pick(&self.exact, keys)
    }

    /// 才拼到 [keys]、后面还没打完的音节。
    pub fn unfinished(&self, keys: &[u8]) -> Vec<u16> {
        self.pick(&self.open, keys)
    }

    /// 只打声母时，它能代表哪几段音节。
    pub fn initials(&self, keys: &[u8]) -> Vec<Range<u16>> {
        let one = |k: u8, c: u8| k == c || k == digit(c);
        let mut out: Vec<_> = self
            .initials
            .iter()
            .filter(|(h, _)| h.len() == keys.len() && h.iter().zip(keys).all(|(&c, &k)| one(k, c)))
            .map(|(_, r)| r.clone())
            .collect();
        // 哈希表的顺序每次开机都变，排一下，同分的候选先后才固定。
        out.sort_by_key(|r| (r.start, r.end));
        out
    }
}
