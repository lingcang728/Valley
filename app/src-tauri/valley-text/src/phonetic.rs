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
