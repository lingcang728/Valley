//! 电脑上跑：`pack 雾凇目录 白霜目录 万象目录 九键英文词表 词库输出 英文补全输出`
//!
//! 词频用白霜和万象的几何平均：两家各自从大语料里统计，都说常用才是真常用。
//! 雾凇只出单字范围和腾讯词表；它自己的词频同一批题首选低 6 个百分点（见 docs/decisions.md）。

use std::collections::{BTreeMap, HashMap, HashSet};
use valley_ime::english;
use valley_ime::pack::{pack, Entry};

/// 引擎的扣分是按这个词频总量调的。
const TOTAL: f64 = 7.5e9;

type Words = HashMap<(String, String), f64>;

fn rows(path: &str) -> Vec<Vec<String>> {
    let s = std::fs::read_to_string(path).unwrap_or_else(|e| panic!("{path}: {e}"));
    s.lines()
        .skip_while(|l| l.trim_end() != "...")
        .skip(1)
        .filter(|l| !l.trim().is_empty() && !l.starts_with('#'))
        .map(|l| l.trim_end().split('\t').map(str::to_string).collect())
        .collect()
}

/// 万象的拼音带声调，去掉；ü 一律写成 v。
fn plain(s: &str) -> String {
    let bare = |c| match c {
        'ā' | 'á' | 'ǎ' | 'à' => 'a',
        'ē' | 'é' | 'ě' | 'è' => 'e',
        'ī' | 'í' | 'ǐ' | 'ì' => 'i',
        'ō' | 'ó' | 'ǒ' | 'ò' => 'o',
        'ū' | 'ú' | 'ǔ' | 'ù' => 'u',
        'ü' | 'ǖ' | 'ǘ' | 'ǚ' | 'ǜ' => 'v',
        c => c,
    };
    s.split(' ').map(|s| s.chars().map(bare).collect::<String>()).map(|s| if s == "nue" { "nve".into() } else { s }).collect::<Vec<_>>().join(" ")
}

fn load(dir: &str, files: &[&str]) -> Words {
    let mut out = Words::new();
    for f in files {
        for r in rows(&format!("{dir}/{f}.dict.yaml")) {
            let Some(reading) = r.get(1).map(|s| plain(s)) else { continue };
            if reading.split(' ').count() != r[0].chars().count() || !reading.split(' ').all(|s| !s.is_empty() && s.bytes().all(|c| c.is_ascii_lowercase())) {
                continue;
            }
            let weight: f64 = r.get(2).and_then(|w| w.parse().ok()).unwrap_or(1.0);
            let w = out.entry((r[0].clone(), reading)).or_default();
            *w = w.max(weight);
        }
    }
    out
}

fn scale(words: &mut Words) {
    let sum: f64 = words.values().sum();
    words.values_mut().for_each(|w| *w *= TOTAL / sum);
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let ice = load(&format!("{}/cn_dicts", a[1]), &["8105", "base", "ext", "others"]);
    let mut frost = load(&format!("{}/cn_dicts", a[2]), &["8105", "base", "ext", "others"]);
    let mut wan = load(&format!("{}/dicts", a[3]), &["zi", "jichu", "duoyin", "diming", "mingren", "yiren"]);
    let syllables: HashSet<&str> = ice.keys().flat_map(|k| k.1.split(' ')).collect();
    for d in [&mut frost, &mut wan] {
        // “嗯 n”这种光一个声母的读音会让每个键都能独立成字。
        d.retain(|k, _| k.1.split(' ').all(|s| syllables.contains(s)));
        scale(d);
    }
    let mut mixed = Words::new();
    for k in frost.keys().chain(wan.keys()) {
        // 单字只收通用规范字：几万个生僻字每键都要排一遍，慢三倍，还挡路。
        if k.0.chars().count() > 1 || ice.contains_key(k) {
            let of = |d: &Words| d.get(k).copied().unwrap_or(0.0) + 0.5;
            mixed.insert(k.clone(), (of(&frost) * of(&wan)).sqrt());
        }
    }
    scale(&mut mixed);

    // 没注音的词靠这个注：先按最长的已知词，再按单字最常用的读音。
    let mut known: HashMap<&str, (Vec<&str>, f64)> = HashMap::new();
    for ((text, reading), &w) in &mixed {
        let k = known.entry(text).or_default();
        if k.0.is_empty() || (w, reading.as_str()) > (k.1, k.0.join(" ").as_str()) {
            *k = (reading.split(' ').collect(), w);
        }
    }
    let mut entries: Vec<Entry> = Vec::new();
    let mut skipped = 0;
    for r in rows(&format!("{}/cn_dicts/tencent.dict.yaml", a[1])) {
        let chars: Vec<char> = r[0].chars().collect();
        let mut reading = Vec::new();
        let mut i = 0;
        while i < chars.len() {
            let hit = (1..=(chars.len() - i).min(6)).rev().find_map(|k| known.get(chars[i..i + k].iter().collect::<String>().as_str()).map(|v| (k, &v.0)));
            let Some((k, v)) = hit else { break };
            reading.extend(v.iter().map(|s| s.to_string()));
            i += k;
        }
        if i < chars.len() {
            skipped += 1;
            continue;
        }
        let weight = r.last().and_then(|w| w.parse().ok()).unwrap_or(1.0);
        entries.push(Entry { text: r[0].clone(), reading, weight });
    }
    entries.extend(mixed.iter().map(|((t, r), &weight)| Entry { text: t.clone(), reading: r.split(' ').map(str::to_string).collect(), weight }));
    let latin: Vec<Entry> = rows(&a[4]).into_iter().map(|r| Entry { text: r[0].clone(), reading: vec![r[1].clone()], weight: r[2].parse().unwrap() }).collect();
    let out = pack(&entries, &latin);
    println!("{} 条，{} 条注不出音跳过，{:.1} MB", entries.len() + latin.len(), skipped, out.len() as f64 / 1e6);
    std::fs::write(&a[5], out).unwrap();

    // 英文：词频用万象的；它把大小写各写一份、频率相同，该怎么写以雾凇的为准。
    let form = |t: &str| t.len() > 1 && t.len() <= 24 && t.bytes().all(|c| c.is_ascii_alphabetic() || c == b'\'' || c == b'-') && t.as_bytes()[0].is_ascii_alphabetic();
    let mut english: BTreeMap<String, (String, bool, f64)> = BTreeMap::new();
    let sources = [(format!("{}/en_dicts/en", a[1]), true), (format!("{}/en_dicts/en_ext", a[1]), true), (format!("{}/dicts/en", a[3]), false)];
    for (path, trusted) in sources {
        for r in rows(&format!("{path}.dict.yaml")).into_iter().filter(|r| form(&r[0])) {
            let weight: f64 = r.get(2).and_then(|w| w.parse().ok()).unwrap_or(1.0);
            let small = |t: &str| t.bytes().filter(u8::is_ascii_lowercase).count();
            let e = english.entry(english::key(&r[0])).or_insert((r[0].clone(), trusted, weight));
            if e.1 == trusted && small(&r[0]) > small(&e.0) {
                e.0 = r[0].clone();
            }
            e.2 = e.2.max(weight);
        }
    }
    // 语料把 don't 拆成了两半，频率不对；口语里常用的补上。
    for w in english::CONTRACTIONS {
        english.insert(english::key(w), (w.to_string(), true, 60_000.0));
    }
    let body: String = english.values().filter(|e| e.1 || e.2 >= 5.0).map(|e| format!("{}\t{}\n", e.0, e.2 as u32)).collect();
    println!("英文 {} 个词", body.lines().count());
    std::fs::write(&a[6], body).unwrap();
}
