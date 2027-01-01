//! 用户选过的词。内存里也是一棵音节树，磁盘上是一行一次的流水，只留在手机里。

use std::collections::{BTreeMap, HashMap};
use std::io::Write;
use std::path::PathBuf;

#[derive(Default)]
struct Node {
    children: BTreeMap<u16, u32>,
    /// 词、选过几次。
    words: Vec<(String, f32)>,
}

pub struct Learned {
    nodes: Vec<Node>,
    file: Option<PathBuf>,
    /// 个人词库借来的词，不进流水，词库改了就整批换。
    lent: Vec<(String, Vec<u16>)>,
}

/// 流水超过这么多行，开机时并成一行一个词。
const LINES: usize = 20_000;

impl Learned {
    pub fn open(file: Option<PathBuf>, ids: &HashMap<&str, u16>) -> Self {
        let mut me = Self { nodes: vec![Node::default()], file, lent: Vec::new() };
        let Some(path) = me.file.clone() else { return me };
        let Ok(all) = std::fs::read_to_string(&path) else { return me };
        let mut lines = 0;
        let mut sum: BTreeMap<(&str, &str), f32> = BTreeMap::new();
        for l in all.lines() {
            let mut p = l.split('\t');
            let (Some(text), Some(reading), Some(n)) = (p.next(), p.next(), p.next().and_then(|n| n.parse::<f32>().ok())) else { continue };
            *sum.entry((text, reading)).or_default() += n;
            lines += 1;
        }
        for (&(text, reading), &n) in &sum {
            if let Some(key) = reading.split(' ').map(|s| ids.get(s).copied()).collect::<Option<Vec<_>>>() {
                me.add(text, &key, n);
            }
        }
        if lines > LINES {
            let body: String = sum.iter().map(|((t, r), n)| format!("{t}\t{r}\t{n}\n")).collect();
            let tmp = path.with_extension("tmp");
            if std::fs::write(&tmp, body).is_ok() {
                let _ = std::fs::rename(tmp, path);
            }
        }
        me
    }

    fn add(&mut self, text: &str, key: &[u16], n: f32) {
        let mut at = 0u32;
        for &s in key {
            let next = self.nodes.len() as u32;
            let to = *self.nodes[at as usize].children.entry(s).or_insert(next);
            if to == next {
                self.nodes.push(Node::default());
            }
            at = to;
        }
        let words = &mut self.nodes[at as usize].words;
        match words.iter_mut().find(|w| w.0 == text) {
            Some(w) => w.1 += n,
            None => words.push((text.to_string(), n)),
        }
        words.retain(|w| w.1 > 0.0);
        words.sort_by(|a, b| b.1.total_cmp(&a.1));
    }

    pub fn lend(&mut self, words: Vec<(String, Vec<u16>)>) {
        for (t, k) in std::mem::take(&mut self.lent) {
            self.add(&t, &k, -1.0);
        }
        for (t, k) in &words {
            self.add(t, k, 1.0);
        }
        self.lent = words;
    }

    pub fn record(&mut self, list: &[(String, Vec<u16>)], syllables: &[String]) {
        let mut body = String::new();
        for (text, key) in list {
            self.add(text, key, 1.0);
            let reading: Vec<&str> = key.iter().map(|&s| syllables[s as usize].as_str()).collect();
            body.push_str(&format!("{text}\t{}\t1\n", reading.join(" ")));
        }
        if let Some(path) = &self.file {
            let _ = std::fs::OpenOptions::new().create(true).append(true).open(path).and_then(|mut f| f.write_all(body.as_bytes()));
        }
    }

    /// 选过几次，个人词库借来的那一份不算。
    fn taught(&self, text: &str, key: &[u16]) -> f32 {
        let node = key.iter().try_fold(0, |at, &s| self.child(at, s));
        let all = node.and_then(|n| self.words(n).iter().find(|w| w.0 == text)).map_or(0.0, |w| w.1);
        all - self.lent.iter().filter(|(t, k)| t == text && k == key).count() as f32
    }

    pub fn knows(&self, text: &str, key: &[u16]) -> bool {
        self.taught(text, key) > 0.0
    }

    /// 忘掉一个词：流水里的记录也真的删掉，不是压一压。没写成就当没忘，免得重启又冒出来。
    pub fn forget(&mut self, text: &str, key: &[u16], syllables: &[String]) -> bool {
        let n = self.taught(text, key);
        if n <= 0.0 {
            return false;
        }
        if let Some(path) = &self.file {
            let reading: Vec<&str> = key.iter().map(|&s| syllables[s as usize].as_str()).collect();
            let head = format!("{text}\t{}\t", reading.join(" "));
            let tmp = path.with_extension("tmp");
            let done = std::fs::read_to_string(path).and_then(|all| {
                let left: String = all.split_inclusive('\n').filter(|l| !l.starts_with(&head)).collect();
                std::fs::write(&tmp, left)?;
                std::fs::rename(&tmp, path)
            });
            if done.is_err() {
                return false;
            }
        }
        self.add(text, key, -n);
        true
    }

    pub fn child(&self, node: u32, syllable: u16) -> Option<u32> {
        self.nodes[node as usize].children.get(&syllable).copied()
    }

    pub fn children(&self, node: u32, ids: &std::ops::Range<u16>) -> impl Iterator<Item = (u16, u32)> + '_ {
        self.nodes[node as usize].children.range(ids.clone()).map(|(&s, &n)| (s, n))
    }

    pub fn words(&self, node: u32) -> &[(String, f32)] {
        &self.nodes[node as usize].words
    }
}
