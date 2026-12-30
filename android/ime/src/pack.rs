//! 把词条编成 [`crate::lexicon`] 认的文件。

use crate::lexicon::{MAGIC, SCALE};
use std::collections::{BTreeMap, BTreeSet, HashMap};

pub struct Entry {
    pub text: String,
    pub reading: Vec<String>,
    pub weight: f64,
}

/// [english] 里的词整个当一个音节。
pub fn pack(entries: &[Entry], english: &[Entry]) -> Vec<u8> {
    let pinyin: BTreeSet<&str> = entries.iter().flat_map(|e| e.reading.iter().map(String::as_str)).collect();
    let words: BTreeSet<&str> = english.iter().map(|e| e.reading[0].as_str()).collect();
    let mut syllables: Vec<&str> = pinyin.iter().copied().collect();
    syllables.extend(words.iter());
    let id: HashMap<&str, u16> = pinyin.iter().enumerate().map(|(i, s)| (*s, i as u16)).collect();
    let en: HashMap<&str, u16> = words.iter().enumerate().map(|(i, s)| (*s, (pinyin.len() + i) as u16)).collect();

    // 同一个读音下同一个词只留权重最高的。
    let mut by: BTreeMap<Vec<u16>, HashMap<&str, f64>> = BTreeMap::new();
    let all = entries.iter().map(|e| (e, e.reading.iter().map(|s| id[s.as_str()]).collect::<Vec<_>>()));
    let more = english.iter().map(|e| (e, vec![en[e.reading[0].as_str()]]));
    for (e, key) in all.chain(more) {
        let w = by.entry(key).or_default().entry(&e.text).or_default();
        *w = w.max(e.weight);
    }

    struct Node {
        syllable: u16,
        best: u16,
        children: BTreeMap<u16, usize>,
        words: Vec<(String, u16)>,
    }
    let mut tree = vec![Node { syllable: 0, best: 0, children: BTreeMap::new(), words: Vec::new() }];
    for (key, words) in by {
        let mut list: Vec<(String, u16)> = words.into_iter().map(|(t, w)| (t.to_string(), ((w + 1.0).ln() as f32 * SCALE) as u16)).collect();
        list.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        let top = list[0].1;
        let mut at = 0;
        tree[0].best = tree[0].best.max(top);
        for s in key {
            at = match tree[at].children.get(&s) {
                Some(&n) => n,
                None => {
                    let n = tree.len();
                    tree.push(Node { syllable: s, best: 0, children: BTreeMap::new(), words: Vec::new() });
                    tree[at].children.insert(s, n);
                    n
                }
            };
            tree[at].best = tree[at].best.max(top);
        }
        tree[at].words = list;
    }

    // 一层一层排，孩子自然就连在一起。
    let mut order = vec![0usize];
    let mut i = 0;
    while i < order.len() {
        order.extend(tree[order[i]].children.values().copied());
        i += 1;
    }
    let (mut nodes, mut words, mut text) = (Vec::new(), Vec::new(), Vec::<u8>::new());
    let (mut child, mut word) = (1u32, 0u32);
    for &n in &order {
        let n = &tree[n];
        nodes.extend(n.syllable.to_le_bytes());
        nodes.extend(n.best.to_le_bytes());
        nodes.extend(child.to_le_bytes());
        nodes.extend(word.to_le_bytes());
        child += n.children.len() as u32;
        word += n.words.len() as u32;
        for (t, w) in &n.words {
            words.extend((text.len() as u32).to_le_bytes());
            words.extend(w.to_le_bytes());
            text.extend(t.as_bytes());
        }
    }
    nodes.extend([0; 4]);
    nodes.extend(child.to_le_bytes());
    nodes.extend(word.to_le_bytes());
    words.extend((text.len() as u32).to_le_bytes());
    words.extend([0; 2]);

    let mut out = MAGIC.to_vec();
    for n in [syllables.len(), pinyin.len(), order.len(), word as usize] {
        out.extend((n as u32).to_le_bytes());
    }
    for s in &syllables {
        out.push(s.len() as u8);
        out.extend(s.as_bytes());
    }
    out.extend(nodes);
    out.extend(words);
    out.extend(text);
    out
}
