//! 电脑上跑：`pack 雾凇目录 英文词表 输出文件`

use std::collections::HashMap;
use valley_ime::pack::{pack, Entry};

fn rows(path: &str) -> Vec<Vec<String>> {
    let s = std::fs::read_to_string(path).unwrap_or_else(|e| panic!("{path}: {e}"));
    s.lines()
        .skip_while(|l| l.trim_end() != "...")
        .skip(1)
        .filter(|l| !l.trim().is_empty() && !l.starts_with('#'))
        .map(|l| l.trim_end().split('\t').map(str::to_string).collect())
        .collect()
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let mut entries = Vec::new();
    // 没注音的词靠这个注：先按最长的已知词，再按单字最常用的读音。
    let mut known: HashMap<String, (Vec<String>, f64)> = HashMap::new();
    for f in ["8105", "base", "ext", "others"] {
        for r in rows(&format!("{}/cn_dicts/{f}.dict.yaml", a[1])) {
            if r.len() < 2 {
                continue;
            }
            let weight = r.get(2).and_then(|w| w.parse().ok()).unwrap_or(1.0);
            let reading: Vec<String> = r[1].split(' ').map(str::to_string).collect();
            if !reading.iter().all(|s| !s.is_empty() && s.bytes().all(|c| c.is_ascii_lowercase())) {
                continue;
            }
            let k = known.entry(r[0].clone()).or_default();
            if weight > k.1 || k.0.is_empty() {
                *k = (reading.clone(), weight);
            }
            entries.push(Entry { text: r[0].clone(), reading, weight });
        }
    }
    let mut skipped = 0;
    for r in rows(&format!("{}/cn_dicts/tencent.dict.yaml", a[1])) {
        let chars: Vec<char> = r[0].chars().collect();
        let mut reading = Vec::new();
        let mut i = 0;
        while i < chars.len() {
            let hit = (1..=(chars.len() - i).min(6)).rev().find_map(|k| known.get(&chars[i..i + k].iter().collect::<String>()).map(|v| (k, &v.0)));
            let Some((k, v)) = hit else { break };
            reading.extend(v.iter().cloned());
            i += k;
        }
        if i < chars.len() {
            skipped += 1;
            continue;
        }
        let weight = r.last().and_then(|w| w.parse().ok()).unwrap_or(1.0);
        entries.push(Entry { text: r[0].clone(), reading, weight });
    }
    let english: Vec<Entry> = rows(&a[2])
        .into_iter()
        .map(|r| Entry { text: r[0].clone(), reading: vec![r[1].clone()], weight: r[2].parse().unwrap() })
        .collect();
    let out = pack(&entries, &english);
    println!("{} 条，{} 条注不出音跳过，{:.1} MB", entries.len() + english.len(), skipped, out.len() as f64 / 1e6);
    std::fs::write(&a[3], out).unwrap();
}
