//! 电脑或手机上跑：`bench 词库 考题.tsv [word single initial open]`，看首选对不对、每键多快。
//! 考题一行一个：数字串、正确的字。

use std::time::Instant;
use valley_ime::{decoder::Tune, lexicon::Lexicon, session::Session};

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let t: Vec<f32> = a[3..].iter().filter_map(|x| x.parse().ok()).collect();
    let d = Tune::default();
    let g = |i: usize, or: f32| t.get(i).copied().unwrap_or(or);
    let tune = Tune { word: g(0, d.word), single: g(1, d.single), initial: g(2, d.initial), open: g(3, d.open) };
    let mut s = Session::open(Lexicon::open(a[1].as_ref()).unwrap(), None, tune);
    let show = std::env::var("SHOW").is_ok();
    let (mut n, mut first, mut five, mut times) = (0, 0, 0, Vec::new());
    for l in std::fs::read_to_string(&a[2]).unwrap().lines() {
        let mut p = l.split('\t');
        let (keys, want) = (p.next().unwrap(), p.next().unwrap_or(""));
        s.clear();
        for c in keys.chars() {
            let at = Instant::now();
            s.key(c);
            times.push(at.elapsed().as_secs_f64() * 1e3);
        }
        let list: Vec<String> = s.candidates().iter().take(5).map(|c| c.text()).collect();
        n += 1;
        first += (list.first().is_some_and(|x| x == want)) as usize;
        five += list.iter().any(|x| x == want) as usize;
        if show {
            println!("{keys}\t{want}\t{}", list.join(" "));
        }
    }
    times.sort_by(f64::total_cmp);
    let at = |q: f64| times[((times.len() - 1) as f64 * q) as usize];
    println!("{n} 题 首选 {:.1}% 前五 {:.1}% | 每键 中位 {:.2} P95 {:.2} P99 {:.2} 最慢 {:.2} ms", first as f64 * 100.0 / n as f64, five as f64 * 100.0 / n as f64, at(0.5), at(0.95), at(0.99), at(1.0));
}
