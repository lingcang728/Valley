//! 拉丁字母的读音骨架、编辑距离和词条归一键：词典匹配和护栏共用。

pub fn fold_char(c: char) -> char {
    if c.is_ascii() {
        c.to_ascii_lowercase()
    } else {
        c.to_lowercase().next().unwrap_or(c)
    }
}

pub fn ascii_compact(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

/// 轻量英语读音骨架：把常见听写混淆音归并（ph→f, ck/c/q→k, z→s, v/w→f, p/b→b, t/d→d, g/k→k, 叠字母合并、去掉非首元音）。
pub fn phonetic_skeleton(s: &str) -> String {
    let raw = ascii_compact(s);
    if raw.is_empty() {
        return String::new();
    }
    let replaced = raw
        .replace("ph", "f")
        .replace("ck", "k")
        .replace("qu", "k")
        .replace("ch", "c")
        .replace("sh", "s")
        .replace("th", "d")
        .replace("gh", "g");
    let mut out = String::with_capacity(replaced.len());
    let mut prev = '\0';
    for (idx, ch) in replaced.chars().enumerate() {
        let mapped = match ch {
            'a' | 'e' | 'i' | 'o' | 'u' | 'y' => {
                if idx == 0 {
                    'a'
                } else {
                    continue;
                }
            }
            'q' | 'c' | 'g' => 'k',
            'z' => 's',
            'v' | 'w' => 'f',
            'p' => 'b',
            't' => 'd',
            'j' => 'g',
            other => other,
        };
        if mapped != prev {
            out.push(mapped);
            prev = mapped;
        }
    }
    out
}

pub fn levenshtein_ascii(a: &str, b: &str) -> usize {
    let ab = a.as_bytes();
    let bb = b.as_bytes();
    let n = ab.len();
    let m = bb.len();
    if n == 0 {
        return m;
    }
    if m == 0 {
        return n;
    }
    let mut prev: Vec<usize> = (0..=m).collect();
    let mut cur = vec![0usize; m + 1];
    for i in 1..=n {
        cur[0] = i;
        for j in 1..=m {
            let cost = usize::from(ab[i - 1] != bb[j - 1]);
            cur[j] = (prev[j] + 1).min(cur[j - 1] + 1).min(prev[j - 1] + cost);
        }
        std::mem::swap(&mut prev, &mut cur);
    }
    prev[m]
}

pub fn norm_key(s: &str) -> String {
    s.chars()
        .filter(|c| !c.is_whitespace())
        .map(fold_char)
        .collect()
}

/// 一个汉字的模糊拼音：不计声调，zh/ch/sh 当 z/c/s，后鼻音当前鼻音。
pub fn fuzzy_syllable(c: char) -> Option<String> {
    use pinyin::ToPinyin;
    let p = c.to_pinyin()?.plain();
    let p = p.strip_prefix("zh").map(|r| format!("z{r}"))
        .or_else(|| p.strip_prefix("ch").map(|r| format!("c{r}")))
        .or_else(|| p.strip_prefix("sh").map(|r| format!("s{r}")))
        .unwrap_or_else(|| p.to_string());
    Some(p.strip_suffix('g').filter(|r| r.ends_with('n')).map(str::to_string).unwrap_or(p))
}

/// 全是汉字时逐字给出模糊拼音，夹了别的就是 `None`。
pub fn syllables(s: &str) -> Option<Vec<String>> {
    let v: Option<Vec<String>> = s.chars().filter(|c| !c.is_whitespace()).map(fuzzy_syllable).collect();
    v.filter(|v| !v.is_empty())
}

fn split_syllable(s: &str) -> (&str, &str) {
    let at = s.find(['a', 'e', 'i', 'o', 'u', 'v']).unwrap_or(0);
    s.split_at(at)
}

/// 两个音节差多少：一样 0，声母或韵母有一样是 0.5，都不一样 1。
fn syllable_cost(a: &str, b: &str) -> f32 {
    if a == b {
        return 0.0;
    }
    let ((ai, af), (bi, bf)) = (split_syllable(a), split_syllable(b));
    if ai == bi || af == bf { 0.5 } else { 1.0 }
}

fn spelled(s: &str) -> String {
    s.chars()
        .filter_map(|c| {
            if c.is_ascii_alphanumeric() { Some(c.to_ascii_lowercase().to_string()) } else { fuzzy_syllable(c) }
        })
        .collect()
}

/// 听错的字读音总是像的，改措辞的不像。手动改词只在这里为真时才学。
pub fn sounds_like(a: &str, b: &str) -> bool {
    if let (Some(x), Some(y)) = (syllables(a), syllables(b)) {
        let mut row: Vec<f32> = (0..=y.len()).map(|j| j as f32).collect();
        for (i, p) in x.iter().enumerate() {
            let mut diag = row[0];
            row[0] = i as f32 + 1.0;
            for (j, q) in y.iter().enumerate() {
                let next = (diag + syllable_cost(p, q)).min(row[j] + 1.0).min(row[j + 1] + 1.0);
                diag = row[j + 1];
                row[j + 1] = next;
            }
        }
        let n = x.len().max(y.len());
        // 两个字的词只对上一半太容易碰巧（完全 / 完成），字多了才放宽。
        return 1.0 - row[y.len()] / n as f32 >= if n >= 3 { 0.5 } else { 0.6 };
    }
    let (p, q) = (spelled(a), spelled(b));
    if p.is_empty() || q.is_empty() {
        return false;
    }
    let close = |x: &str, y: &str| 1.0 - levenshtein_ascii(x, y) as f32 / x.len().max(y.len()) as f32;
    let (sp, sq) = (phonetic_skeleton(&p), phonetic_skeleton(&q));
    // 汉字和英文之间只能靠辅音骨架比，拼写本来就对不上。
    close(&p, &q) >= 0.6 || (sp.len().min(sq.len()) >= 2 && close(&sp, &sq) >= 0.5)
}

#[cfg(test)]
mod sound_tests {
    use super::sounds_like;

    /// 都取自用户词典里真实学过的改动。
    #[test]
    fn mishearing_sounds_alike_and_rewording_does_not() {
        for (a, b) in [("平坦", "平潭"), ("三股", "山谷"), ("真讯处", "腾讯出"), ("二金码", "邀请码"), ("反应", "翻译"),
            ("外立", "Valley"), ("千问", "Qwen"), ("奥斯托", "Astra"), ("cloud code", "Claude Code"), ("randomizer", "Readmaster")] {
            assert!(sounds_like(a, b), "{a} {b}");
        }
        for (a, b) in [("完全", "完成"), ("信息", "新增"), ("才会", "为我"), ("桌面上", "移动端"), ("要想", "按照"),
            ("ASR", "SME2"), ("方案", "计划"), ("ZeppBridge", "opencode"), ("一个长期工作", "vpn")] {
            assert!(!sounds_like(a, b), "{a} {b}");
        }
    }
}
