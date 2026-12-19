//! 护栏：`check_deep` 是云端整理现在用的宽松护栏；`check_with_terms` 是严格护栏（评测经 `valley.exe --guard` 调用）。
use std::collections::BTreeSet;
use std::sync::OnceLock;

use regex::Regex;
use unicode_normalization::UnicodeNormalization;

use crate::phonetic::{levenshtein_ascii, norm_key, phonetic_skeleton};

const DIG: [char; 10] = ['零', '一', '二', '三', '四', '五', '六', '七', '八', '九'];
const NEGATIONS: [char; 9] = ['不', '没', '别', '未', '无', '非', '莫', '勿', '甭'];
const FILLER_LATIN: [&str; 10] = ["uh", "um", "emm", "en", "ok", "okay", "yeah", "like", "so", "well"];

fn int_cn(mut n: u64) -> String {
    if n == 0 {
        return "零".into();
    }
    const UNITS4: [&str; 4] = ["", "万", "亿", "万亿"];
    let mut parts = Vec::new();
    while n > 0 {
        parts.push((n % 10000) as u32);
        n /= 10000;
    }
    if parts.len() > UNITS4.len() {
        return parts.into_iter().rev().map(|p| p.to_string()).collect::<String>();
    }
    let mut out = String::new();
    for i in (0..parts.len()).rev() {
        let p = parts[i];
        if p == 0 {
            if !out.is_empty() && !out.ends_with('零') {
                out.push('零');
            }
            continue;
        }
        let mut seg = String::new();
        let mut zero = false;
        for (j, u) in [(1000u32, "千"), (100, "百"), (10, "十"), (1, "")] {
            let d = (p / j % 10) as usize;
            if d == 0 {
                zero = !seg.is_empty();
            } else {
                if zero {
                    seg.push('零');
                }
                seg.push(DIG[d]);
                seg.push_str(u);
                zero = false;
            }
        }
        if !out.is_empty() && p < 1000 && !out.ends_with('零') {
            out.push('零');
        }
        out.push_str(&seg);
        out.push_str(UNITS4[i]);
    }
    while out.ends_with('零') {
        out.pop();
    }
    if let Some(rest) = out.strip_prefix("一十") {
        format!("十{rest}")
    } else {
        out
    }
}

fn digits_read(s: &str) -> String {
    s.chars().filter_map(|c| c.to_digit(10).map(|d| DIG[d as usize])).collect()
}

pub fn spoken_numbers(text: &str) -> String {
    static RE_PCT: OnceLock<Regex> = OnceLock::new();
    static RE_YEAR: OnceLock<Regex> = OnceLock::new();
    static RE_NUM: OnceLock<Regex> = OnceLock::new();
    let re_pct = RE_PCT.get_or_init(|| Regex::new(r"(\d+(?:\.\d+)?)%").unwrap());
    let re_year = RE_YEAR.get_or_init(|| Regex::new(r"(\d{4})年").unwrap());
    let re_num = RE_NUM.get_or_init(|| Regex::new(r"\d+(?:\.\d+)*").unwrap());

    let t: String = text.nfkc().collect();
    let t = re_pct.replace_all(&t, "百分之$1");
    let t = re_year.replace_all(&t, |caps: &regex::Captures| format!("{}年", digits_read(&caps[1])));
    let t = t.replace(',', "");
    re_num
        .replace_all(&t, |caps: &regex::Captures| {
            let mut segs = caps[0].split('.');
            let a = segs.next().unwrap_or("");
            let head = if (a.len() > 1 && a.starts_with('0')) || a.len() > 16 {
                digits_read(a)
            } else {
                match a.parse::<u64>() {
                    Ok(n) => int_cn(n),
                    Err(_) => digits_read(a),
                }
            };
            let mut res = head;
            for b in segs {
                res.push('点');
                res.push_str(&digits_read(b));
            }
            res
        })
        .into_owned()
}

fn spoken(text: &str) -> String {
    spoken_numbers(text).replace('两', "二")
}

fn cn_digit(c: char) -> Option<u64> {
    match c {
        '零' => Some(0),
        '一' => Some(1),
        '二' | '两' => Some(2),
        '三' => Some(3),
        '四' => Some(4),
        '五' => Some(5),
        '六' => Some(6),
        '七' => Some(7),
        '八' => Some(8),
        '九' => Some(9),
        _ => None,
    }
}

fn cn_int_to_arabic(s: &str) -> Option<String> {
    if s.is_empty() {
        return None;
    }
    // 纯逐字读法（如 一七三 / 三六 / 二零二六 / 一九一六六）直接转成数字串，与位值读法（一百七十三 / 二千零二十六）归到同一标准值。
    if !s.chars().any(|c| matches!(c, '十' | '百' | '千' | '万' | '亿')) {
        let mut out = String::with_capacity(s.len());
        for c in s.chars() {
            out.push(char::from_digit(cn_digit(c)? as u32, 10)?);
        }
        return Some(out);
    }
    let mut total: u64 = 0;
    let mut section: u64 = 0;
    let mut cur: Option<u64> = None;
    for c in s.chars() {
        if let Some(d) = cn_digit(c) {
            cur = Some(match cur {
                Some(prev) => prev.saturating_mul(10).saturating_add(d),
                None => d,
            });
        } else {
            match c {
                '十' => {
                    section = section.saturating_add(cur.unwrap_or(1).saturating_mul(10));
                    cur = None;
                }
                '百' => {
                    section = section.saturating_add(cur.unwrap_or(1).saturating_mul(100));
                    cur = None;
                }
                '千' => {
                    section = section.saturating_add(cur.unwrap_or(1).saturating_mul(1000));
                    cur = None;
                }
                '万' => {
                    section = section.saturating_add(cur.unwrap_or(0));
                    total = total.saturating_add(section.max(1).saturating_mul(10_000));
                    section = 0;
                    cur = None;
                }
                '亿' => {
                    section = section.saturating_add(cur.unwrap_or(0));
                    total = total.saturating_add(section.max(1).saturating_mul(100_000_000));
                    section = 0;
                    cur = None;
                }
                _ => return None,
            }
        }
    }
    let val = total.saturating_add(section).saturating_add(cur.unwrap_or(0));
    Some(val.to_string())
}

fn canonical_num_run(run: &str) -> String {
    // 去掉口吃重复尾单位（如 二十十 -> 二十、一百百 -> 一百）
    let mut dedup = String::with_capacity(run.len());
    let mut prev = '\0';
    for c in run.chars() {
        if matches!(c, '十' | '百' | '千' | '万' | '亿') && c == prev {
            continue;
        }
        dedup.push(c);
        prev = c;
    }
    let mut segs = dedup.split('点');
    let head = segs.next().unwrap_or("");
    let mut out = cn_int_to_arabic(head).unwrap_or_else(|| head.to_string());
    for frac in segs {
        if frac.is_empty() {
            continue;
        }
        out.push('.');
        let digits: Option<String> = frac
            .chars()
            .map(|c| cn_digit(c).and_then(|d| char::from_digit(d as u32, 10)))
            .collect();
        out.push_str(&digits.unwrap_or_else(|| frac.to_string()));
    }
    out
}

pub fn numbers(text: &str) -> Vec<String> {
    static RE_JOIN_UNIT: OnceLock<Regex> = OnceLock::new();
    static RE_RUNS: OnceLock<Regex> = OnceLock::new();
    static RE_ONLY_UNIT: OnceLock<Regex> = OnceLock::new();
    // 只合并数字与后续单位/点之间的空格（如「4 点」「100 万」），保留两个独立数字之间的空格以免粘连（如「21.02 24点」）。
    let re_join_unit = RE_JOIN_UNIT.get_or_init(|| {
        Regex::new(r"([零一二三四五六七八九十百千万亿])\s+([十百千万亿点])").unwrap()
    });
    // 必须以「零~十」开头：避免把副词「千万」「万一」或同音词「千万三点五」误判成 10000003.5 / 10001。
    let re_runs = RE_RUNS.get_or_init(|| {
        Regex::new(r"[零一二三四五六七八九十][零一二三四五六七八九十百千万亿点]+").unwrap()
    });
    let re_only_unit = RE_ONLY_UNIT.get_or_init(|| Regex::new(r"^[十百千万亿点]+$").unwrap());

    let spoken_t = spoken(text);
    let t = re_join_unit.replace_all(&spoken_t, "$1$2");
    let mut runs: Vec<String> = re_runs
        .find_iter(&t)
        .map(|m| m.as_str())
        .filter(|r| !re_only_unit.is_match(r) && *r != "一点")
        .map(canonical_num_run)
        .collect();
    runs.sort();
    runs
}

fn number_set(text: &str) -> BTreeSet<String> {
    numbers(text).into_iter().collect()
}

/// 只在重起句之前出现过的数：数串前 3 个字在其后 12 个字内又出现一遍（说了一半退回去重说）。
/// 同一个数只要有一处不是这种情况，就不算放弃。
fn abandoned_numbers(text: &str) -> BTreeSet<String> {
    static RE_RUNS: OnceLock<Regex> = OnceLock::new();
    let re_runs = RE_RUNS.get_or_init(|| {
        Regex::new(r"[零一二三四五六七八九十][零一二三四五六七八九十百千万亿点]+").unwrap()
    });
    let t = spoken(text);
    let chars: Vec<(usize, char)> = t.char_indices().collect();
    let at = |byte: usize| chars.partition_point(|(i, _)| *i < byte);
    let mut abandoned = BTreeSet::new();
    let mut kept = BTreeSet::new();
    for m in re_runs.find_iter(&t) {
        if m.as_str().chars().all(|c| matches!(c, '十' | '百' | '千' | '万' | '亿' | '点')) || m.as_str() == "一点" {
            continue;
        }
        let value = canonical_num_run(m.as_str());
        let (start, end) = (at(m.start()), at(m.end()));
        let restarted = start >= 3 && {
            let prefix: String = chars[start - 3..start].iter().map(|(_, c)| c).collect();
            let after: String = chars[end..(end + 12).min(chars.len())].iter().map(|(_, c)| c).collect();
            prefix.chars().all(|c| !c.is_whitespace()) && after.contains(&prefix)
        };
        if restarted { abandoned.insert(value); } else { kept.insert(value); }
    }
    abandoned.difference(&kept).cloned().collect()
}

/// 把提示里「错词→正词」中输出确实采用了的那几对，先替换进原文。只换输出里有正词、原文里有错词的。
fn apply_hinted_fixes<'a>(source: &'a str, polished: &str, terms: &[String]) -> std::borrow::Cow<'a, str> {
    let mut out = std::borrow::Cow::Borrowed(source);
    for t in terms {
        let Some((wrong, right)) = t.split_once('→') else { continue };
        let (wrong, right) = (wrong.trim(), right.trim());
        if wrong.is_empty() || right.is_empty() || !polished.contains(right) {
            continue;
        }
        // 英文错词大小写不定（提示 tabs→Typeless，识别出的是 TabS），按不分大小写找。
        let re = Regex::new(&format!("(?i){}", regex::escape(wrong))).unwrap();
        if !re.is_match(&out) {
            continue;
        }
        out = std::borrow::Cow::Owned(re.replace_all(&out, regex::NoExpand(right)).into_owned());
    }
    out
}

fn non_neg_re() -> &'static Regex {
    static RE_NON_NEG: OnceLock<Regex> = OnceLock::new();
    RE_NON_NEG.get_or_init(|| {
        Regex::new(concat!(
            r"不过|不仅|不但|不管|不论|不如|不对|不是吗|没错|无论|非常|莫非|别人|别的|分别|区别|差别|告别|无聊|除非|",
            r"是不是|要不要|能不能|有没有|好不好|对不对|行不行|不会吧|不算|不至于|不止|不只|",
            r"岂不是|岂不|莫不是|不少|不错|不小|不大|不长|不短|不高|不低|不久|不远|不赖|不愧|不妨|不光|不单|不独|不料|",
            r"忍不住|禁不住|对不住|说不定|搞不好|弄不好|怪不得|恨不得|舍不得|免不了|少不了|受不了|了不得|不得了|差不多|不由得|不自觉|不知不觉|迫不及待|毫不犹豫"
        )).unwrap()
    })
}

pub fn negations(text: &str) -> BTreeSet<char> {
    let t = non_neg_re().replace_all(text, "");
    NEGATIONS.iter().copied().filter(|&n| t.contains(n)).collect()
}

/// 统计真实否定词出现次数（去掉固定非否定词组、正反疑问、口癖插字和同类口吃叠词，如「不用那个就不用」「你不要你不要」）。
pub fn negation_count(text: &str) -> usize {
    static RE_SAME_STUT: OnceLock<Regex> = OnceLock::new();
    // 只折叠“同一个否定词”的紧邻/夹口癖/夹主语重复（如「不用那个就不用」「你不要，你不要」），绝不把两个不同否定词（「不要那个，没有」）误并成一个。
    let same_stut = RE_SAME_STUT.get_or_init(|| {
        const WORDS: [&str; 9] = ["不知道", "不要", "不用", "不能", "不是", "没有", "没法", "不会", "不行"];
        let gap = r"(?:[，,、\s]|那个|这个|就是|然后|其实|嗯|呃|啊|就|还|也|我|你|他|她|它|这){0,6}";
        let pat = WORDS
            .iter()
            .map(|w| format!("(?:{w})(?:{gap}{w})+"))
            .collect::<Vec<_>>()
            .join("|");
        Regex::new(&pat).unwrap()
    });
    let t = non_neg_re().replace_all(text, "");
    let t = same_stut.replace_all(&t, |caps: &regex::Captures| {
        // 保留单次核心否定词，确保「不用那个就不用」→「不用」
        ["不知道", "不要", "不用", "不能", "不是", "没有", "没法", "不会", "不行"]
            .iter()
            .copied()
            .find(|w| caps[0].starts_with(w))
            .unwrap_or(&caps[0])
            .to_string()
    });
    let mut count = 0usize;
    let mut prev_neg: Option<char> = None;
    for ch in t.chars() {
        if NEGATIONS.contains(&ch) {
            if prev_neg != Some(ch) {
                count += 1;
                prev_neg = Some(ch);
            }
        } else if !ch.is_whitespace() && !matches!(ch, '，' | ',' | '、') {
            prev_neg = None;
        }
    }
    count
}

/// 判断 `source -> polished` 的否定次数减少是否“仅仅折叠了原本重复出现 >=2 次的同一核心否定词（且输出仍保留 >=1 次）”，
/// 绝不放行任何从 1 次掉到 0 次的独立否定（如「不是…不是…不需要 → 不是…不是…需要」）。
fn only_collapsed_repeated_negation(source: &str, polished: &str) -> bool {
    let sa = non_neg_re().replace_all(source, "");
    let sb = non_neg_re().replace_all(polished, "");
    const CORE: [&str; 10] = ["不知道", "不需要", "不要", "不用", "不能", "不是", "没有", "没法", "不会", "不行"];
    let mut collapsed_any = false;
    for w in CORE {
        let ca = sa.matches(w).count();
        let cb = sb.matches(w).count();
        if cb < ca {
            if ca < 2 || cb == 0 {
                return false;
            }
            collapsed_any = true;
        }
    }
    collapsed_any
}

fn has_self_correction_cue(text: &str) -> bool {
    ["不对", "不是不是", "重说", "说错了", "我是说", "哦不"]
        .iter()
        .any(|k| text.contains(k))
}

fn is_han_char(c: char) -> bool {
    matches!(c as u32, 0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xF900..=0xFAFF)
}

/// 检测输出中凭空新增的连续未知汉字与总未知汉字比例，拦截「破局式的 → 高雅空转计划式的」这类中文幻觉。
pub fn novel_han_stats(source: &str, polished: &str, allowed_terms: &[String]) -> (usize, usize, f64) {
    const PARTICLES: &str = "的得地了着过呢吧嘛呀啊哦嗯呃哈这那它他她我你您们是就也都很再还把被给跟和与或及但而却如果因为所以并且而且虽然但是";
    let mut known: BTreeSet<char> = spoken(source).chars().filter(|&c| is_han_char(c)).collect();
    for term in allowed_terms {
        for ch in term.chars() {
            if is_han_char(ch) {
                known.insert(ch);
            }
        }
    }
    let mut max_run = 0usize;
    let mut cur_run = 0usize;
    let mut novel_total = 0usize;
    let mut han_total = 0usize;
    for ch in spoken(polished).chars() {
        if !is_han_char(ch) {
            cur_run = 0;
            continue;
        }
        han_total += 1;
        if !known.contains(&ch) && !PARTICLES.contains(ch) {
            novel_total += 1;
            cur_run += 1;
            max_run = max_run.max(cur_run);
        } else {
            cur_run = 0;
        }
    }
    (max_run, novel_total, novel_total as f64 / han_total.max(1) as f64)
}

pub fn latin(text: &str) -> BTreeSet<String> {
    static RE_VER: OnceLock<Regex> = OnceLock::new();
    static RE_LAT: OnceLock<Regex> = OnceLock::new();
    let re_ver = RE_VER.get_or_init(|| Regex::new(r"(?i)\bv?\d+(?:\.\d+){1,3}\b").unwrap());
    let re_lat = RE_LAT.get_or_init(|| Regex::new(r"(?i)[a-z][a-z0-9]*(?:[.\-_+][a-z0-9]+)*").unwrap());

    let t: String = text.nfkc().collect();
    let t = re_ver.replace_all(&t, " ");
    re_lat
        .find_iter(&t)
        .map(|m| m.as_str().to_lowercase())
        .filter(|w| !FILLER_LATIN.contains(&w.as_str()))
        .collect()
}

fn collapse_repeats(mut chars: Vec<char>) -> Vec<char> {
    // 1. 紧邻重复（1..=12 字）
    for n in (1..=12usize).rev() {
        if chars.len() < 2 * n {
            continue;
        }
        let mut out = Vec::with_capacity(chars.len());
        let mut i = 0;
        while i < chars.len() {
            if i + 2 * n <= chars.len() && chars[i..i + n] == chars[i + n..i + 2 * n] {
                out.extend_from_slice(&chars[i..i + n]);
                let pat = &chars[i..i + n];
                let mut j = i + n;
                while j + n <= chars.len() && &chars[j..j + n] == pat {
                    j += n;
                }
                i = j;
            } else {
                out.push(chars[i]);
                i += 1;
            }
        }
        chars = out;
    }
    // 2. 口语重起句（4..=10 字的中文起句隔 1..=6 个未说完的残字后再次起句，如「以及我希望你能为我以及我希望你能把」；
    //    要求片段至少含 3 个非 ASCII 汉字，避免把同句两次提到同一英文专名如「Typeless 的延迟跟 Typeless」误删中间文字）
    for n in (4..=10usize).rev() {
        let mut out = Vec::with_capacity(chars.len());
        let mut i = 0;
        'outer: while i < chars.len() {
            if chars.len().saturating_sub(i) >= 2 * n + 1
                && chars[i..i + n].iter().filter(|c| !c.is_ascii()).count() >= 3
            {
                for gap in 1..=6usize {
                    if i + 2 * n + gap <= chars.len()
                        && chars[i..i + n] == chars[i + n + gap..i + 2 * n + gap]
                    {
                        i += n + gap;
                        continue 'outer;
                    }
                }
            }
            out.push(chars[i]);
            i += 1;
        }
        chars = out;
    }
    chars
}

pub fn content(text: &str) -> Vec<char> {
    static RE_FILLERS: OnceLock<Regex> = OnceLock::new();
    static RE_CORR: OnceLock<Regex> = OnceLock::new();
    let re_fillers = RE_FILLERS.get_or_init(|| {
        Regex::new(r"就是说|我们说|怎么说呢|怎么说|对不对|对吧|应该说|就是那个|呃那个|其实呢|然后呢|这样子|什么的|好吧|的话|那个|这个|就是|然后|其实|那么|哎呀|嗯|呃|啊|哦|唉|诶|哎|呢|吧|嘛|啦|呀|哈").unwrap()
    });
    let re_corr = RE_CORR.get_or_init(|| Regex::new(r"[^\W_]{2,4}(?:不对|哦不|我是说|不是不是|说错了|重说)").unwrap());

    let t: String = text.nfkc().collect::<String>().to_lowercase();
    let t = re_fillers.replace_all(&t, "");
    let t: String = t.chars().filter(|c| c.is_alphanumeric()).collect();
    let t = re_corr.replace_all(&t, "");
    collapse_repeats(t.chars().collect())
}

pub fn edit_ops(a: &[char], b: &[char]) -> (usize, usize, usize) {
    // 相同的结尾必走对角线。保留原来的平局优先级，避免改变防护判定。
    if a == b {
        return (0, 0, 0);
    }
    let suffix = a.iter().rev().zip(b.iter().rev()).take_while(|(x, y)| x == y).count();
    let (a, b) = (&a[..a.len() - suffix], &b[..b.len() - suffix]);
    let n = a.len();
    let m = b.len();
    if n == 0 || m == 0 {
        return (0, n, m);
    }
    let mut prev: Vec<usize> = (0..=m).collect();
    let mut ops_prev: Vec<(usize, usize, usize)> = (0..=m).map(|j| (0, 0, j)).collect();
    let mut cur = vec![0usize; m + 1];
    let mut ops_cur = vec![(0usize, 0usize, 0usize); m + 1];
    for i in 1..=n {
        cur[0] = i;
        ops_cur[0] = (0, i, 0);
        for j in 1..=m {
            if a[i - 1] == b[j - 1] {
                cur[j] = prev[j - 1];
                ops_cur[j] = ops_prev[j - 1];
                continue;
            }
            let s = prev[j - 1] + 1;
            let d = prev[j] + 1;
            let ins = cur[j - 1] + 1;
            let best = s.min(d).min(ins);
            cur[j] = best;
            if best == s {
                let o = ops_prev[j - 1];
                ops_cur[j] = (o.0 + 1, o.1, o.2);
            } else if best == d {
                let o = ops_prev[j];
                ops_cur[j] = (o.0, o.1 + 1, o.2);
            } else {
                let o = ops_cur[j - 1];
                ops_cur[j] = (o.0, o.1, o.2 + 1);
            }
        }
        std::mem::swap(&mut prev, &mut cur);
        std::mem::swap(&mut ops_prev, &mut ops_cur);
    }
    ops_prev[m]
}

fn content_loss_detail(source: &str, polished: &str) -> (f64, usize, usize) {
    let a = content(&spoken(source));
    let b = content(&spoken(polished));
    let (_, del, _) = edit_ops(&a, &b);
    (del as f64 / a.len().max(1) as f64, del, a.len())
}

pub fn content_loss(source: &str, polished: &str) -> f64 {
    content_loss_detail(source, polished).0
}

fn str_sim(a: &str, b: &str) -> f64 {
    let ac: Vec<char> = a.chars().collect();
    let bc: Vec<char> = b.chars().collect();
    let max_len = ac.len().max(bc.len());
    if max_len == 0 {
        return 1.0;
    }
    let (s, d, i) = edit_ops(&ac, &bc);
    1.0 - (s + d + i) as f64 / max_len as f64
}

// 在转成集合之前识别相邻的两个错词。否则 type 先与 Typeless 配对后，
// this 会被误判成独立丢词。只认当次术语表中、输出实际新增的近音词。
fn latin_source(source: &str, polished: &str, terms: &[String]) -> BTreeSet<String> {
    if terms.is_empty() { return latin(source); }
    static TOKEN: OnceLock<Regex> = OnceLock::new();
    let token = TOKEN.get_or_init(|| Regex::new(r"[a-zA-Z0-9_]+(?:[.+-][a-zA-Z0-9_]+)*").unwrap());
    let tokens: Vec<_> = token.find_iter(source).collect();
    let mut remaining = std::collections::HashMap::new();
    for m in token.find_iter(polished) {
        *remaining.entry(m.as_str().to_ascii_lowercase()).or_insert(0usize) += 1;
    }
    for m in &tokens {
        if let Some(n) = remaining.get_mut(&m.as_str().to_ascii_lowercase()) {
            *n = n.saturating_sub(1);
        }
    }
    let mut corrected = String::new();
    let mut cursor = 0;
    for pair in tokens.windows(2) {
        let (a, b) = (pair[0], pair[1]);
        if a.start() < cursor || !source[a.end()..b.start()].chars().all(char::is_whitespace)
            || ![a, b].iter().all(|m| (2..=20).contains(&m.len()) && m.as_str().bytes().all(|c| c.is_ascii_alphabetic()))
        { continue; }
        let left = a.as_str().to_ascii_lowercase();
        let joined = format!("{left}{}", b.as_str().to_ascii_lowercase());
        for term in terms {
            let t = term.to_ascii_lowercase();
            let Some(n) = remaining.get_mut(&t) else { continue };
            if *n == 0 || !t.starts_with(&left) || t.len() < left.len() + 2
                || !t.bytes().all(|c| c.is_ascii_alphabetic()) || str_sim(&joined, &t) < 0.6 { continue; }
            let sound = phonetic_skeleton(&t);
            if sound.len() >= 3 && levenshtein_ascii(
                &phonetic_skeleton(&joined), &sound) <= 1 {
                corrected.push_str(&source[cursor..a.start()]);
                corrected.push_str(term);
                cursor = b.end();
                *n -= 1;
                break;
            }
        }
    }
    if cursor == 0 { return latin(source); }
    corrected.push_str(&source[cursor..]);
    latin(&corrected)
}

fn matches_allowed_target(sub: &str, targets: &[(String, String)]) -> bool {
    if sub.len() < 3 {
        return false;
    }
    let sub_sk = phonetic_skeleton(sub);
    let sub_digits: String = sub.chars().filter(|c| c.is_ascii_digit()).collect();
    targets.iter().any(|(wn, wsk)| {
        let wn_digits: String = wn.chars().filter(|c| c.is_ascii_digit()).collect();
        if !sub_digits.is_empty() && sub_digits != wn_digits {
            return false;
        }
        let sim = str_sim(sub, wn);
        let is_prefix = wn.len() >= sub.len() + 2 && wn.starts_with(sub);
        let sk_dist = levenshtein_ascii(&sub_sk, wsk);
        let sk_max = sub_sk.len().max(wsk.len()).max(1) as f64;
        let sk_sim = 1.0 - sk_dist as f64 / sk_max;
        let same_head = sub.as_bytes().first() == wn.as_bytes().first();
        let shared_prefix = sub.bytes().zip(wn.bytes()).take_while(|(a, b)| a == b).count();
        // 词典长词的前缀同源纠错（如听写语境下 TypeScript → Typeless），排除短词吞长词（如 Java 吞 JavaScript）。
        let stem_fix = wn.len() >= 6
            && sub.len().abs_diff(wn.len()) <= 3
            && shared_prefix >= 4
            && sim >= 0.38;
        let near_sound = wsk.len() >= 3
            && sub_sk.len() >= 3
            && ((sk_dist <= 1
                && (sim >= 0.35 || (wsk.len() >= 4 && sub_sk.len() >= 4 && same_head)))
                || (wsk.len() >= 4
                    && sub_sk.len() >= 4
                    && same_head
                    && sk_dist <= 2
                    && sk_sim >= 0.55
                    && sim >= 0.25));
        sim >= 0.48 || is_prefix || stem_fix || near_sound
    })
}

/// 过滤掉合理的英文分词变化（m4queen ↔ m4 + queen）和拼写/词典修复（market down → markdown、typress → Typeless），
/// 只留下真正丢失的技术词或凭空幻觉出来的英文词。
fn filter_latin_diffs(
    la: &BTreeSet<String>,
    lb: &BTreeSet<String>,
    allowed_terms: &[String],
) -> (Vec<String>, Vec<String>) {
    let lost: Vec<String> = la.difference(lb).cloned().collect();
    let added: Vec<String> = lb.difference(la).cloned().collect();
    if lost.is_empty() && added.is_empty() {
        return (lost, added);
    }

    let norm_alnum = |s: &str| -> String { s.chars().filter(|c| c.is_ascii_alphanumeric()).collect() };
    let allowed_words: BTreeSet<String> = allowed_terms
        .iter()
        .flat_map(|t| latin(t).into_iter())
        .collect();

    // 1. 先检查整体连写/拆词等价（如 m4queen ↔ m4 + queen；market + down ↔ markdown），避免被单字高相似拆半
    if !lost.is_empty() && !added.is_empty() {
        let lost_c: String = lost.iter().map(|s| norm_alnum(s)).collect();
        let added_c: String = added.iter().map(|s| norm_alnum(s)).collect();
        let mut whole_ok = str_sim(&lost_c, &added_c) >= 0.72;
        if !whole_ok && lost.len() == 2 {
            let rev = format!("{}{}", norm_alnum(&lost[1]), norm_alnum(&lost[0]));
            whole_ok = str_sim(&rev, &added_c) >= 0.72;
        }
        if !whole_ok && added.len() == 2 {
            let rev = format!("{}{}", norm_alnum(&added[1]), norm_alnum(&added[0]));
            whole_ok = str_sim(&lost_c, &rev) >= 0.72;
        }
        if whole_ok {
            return (Vec::new(), Vec::new());
        }
    }

    let mut keep_lost = vec![true; lost.len()];
    let mut keep_added = vec![true; added.len()];

    // 2. 单对单：词典音近修复、高相似度拼写修复，或重复塌陷（如 queenqueenqueen3.8 → queen3.8）
    for (ai, a) in added.iter().enumerate() {
        let an = norm_alnum(a);
        let is_dict_word = allowed_words.contains(a);
        let an_target = is_dict_word.then(|| [(an.clone(), phonetic_skeleton(&an))]);
        for (li, l) in lost.iter().enumerate() {
            if !keep_lost[li] {
                continue;
            }
            let ln = norm_alnum(l);
            let sim = str_sim(&ln, &an);
            let collapse_sub = ln.len() >= an.len() + 3 && an.len() >= 4 && ln.contains(&an);
            let dict_match = an_target
                .as_ref()
                .is_some_and(|t| matches_allowed_target(&ln, t));
            if dict_match || sim >= 0.65 || collapse_sub {
                keep_lost[li] = false;
                keep_added[ai] = false;
                break;
            }
        }
    }

    // 2b. 同句里已出现过正确词典词或基础英文词时：
    //     - 把 Tablet/Tabular/Template/DeepSeekTypeList/Deep 修回输出中已有的词典词（lb ∩ allowed_words）
    //     - 把 1 字符错听或复数形态（dapi→api、dots→dot、agents→agent）归并回输出中已有的词（数字必须一致）
    let lb_allowed: Vec<(String, String)> = lb
        .iter()
        .filter(|w| allowed_words.contains(*w))
        .map(|w| {
            let wn = norm_alnum(w);
            let sk = phonetic_skeleton(&wn);
            (wn, sk)
        })
        .collect();
    let lb_norms: Vec<String> = lb.iter().map(|w| norm_alnum(w)).filter(|w| w.len() >= 3).collect();
    let lb_close = |sub: &str| -> bool {
        if sub.len() < 4 {
            return false;
        }
        let sub_digits: String = sub.chars().filter(|c| c.is_ascii_digit()).collect();
        lb_norms.iter().any(|w| {
            let w_digits: String = w.chars().filter(|c| c.is_ascii_digit()).collect();
            if sub_digits != w_digits {
                return false;
            }
            let dist = levenshtein_ascii(sub, w);
            (dist == 1 && str_sim(sub, w) >= 0.75)
                || (sub.len() == w.len() + 2
                    && sub.starts_with(w.as_str())
                    && matches!(&sub[w.len()..], "es" | "ed"))
        })
    };
    for (li, l) in lost.iter().enumerate() {
        if !keep_lost[li] {
            continue;
        }
        let ln = norm_alnum(l);
        if !lb_allowed.is_empty() {
            if matches_allowed_target(&ln, &lb_allowed) {
                keep_lost[li] = false;
                continue;
            }
            // 粘连错词：如 deepseektypelist = deepseek(已在输出) + typelist(音近 typeless)
            let compound_ok = lb_norms.iter().any(|prefix| {
                ln.starts_with(prefix.as_str())
                    && ln.len() >= prefix.len() + 3
                    && matches_allowed_target(&ln[prefix.len()..], &lb_allowed)
            }) || lb_norms.iter().any(|suffix| {
                ln.ends_with(suffix.as_str())
                    && ln.len() >= suffix.len() + 3
                    && matches_allowed_target(&ln[..ln.len() - suffix.len()], &lb_allowed)
            });
            if compound_ok {
                keep_lost[li] = false;
                continue;
            }
        }
        if lb_close(&ln) {
            keep_lost[li] = false;
        }
    }

    // 3. 剩余子集的连写/拆词等价（同一句里同时有普通修词和连写拆词时）
    let rem_lost: Vec<String> = lost
        .iter()
        .enumerate()
        .filter(|(i, _)| keep_lost[*i])
        .map(|(_, s)| norm_alnum(s))
        .collect();
    let rem_added: Vec<String> = added
        .iter()
        .enumerate()
        .filter(|(i, _)| keep_added[*i])
        .map(|(_, s)| norm_alnum(s))
        .collect();
    if !rem_lost.is_empty() && !rem_added.is_empty() {
        let lc: String = rem_lost.concat();
        let ac: String = rem_added.concat();
        let mut paired = str_sim(&lc, &ac) >= 0.72;
        if !paired && rem_lost.len() == 2 {
            paired = str_sim(&format!("{}{}", rem_lost[1], rem_lost[0]), &ac) >= 0.72;
        }
        if !paired && rem_added.len() == 2 {
            paired = str_sim(&lc, &format!("{}{}", rem_added[1], rem_added[0])) >= 0.72;
        }
        if paired {
            for f in &mut keep_lost {
                *f = false;
            }
            for f in &mut keep_added {
                *f = false;
            }
        }
    }

    let final_lost = lost
        .into_iter()
        .enumerate()
        .filter(|(i, _)| keep_lost[*i])
        .map(|(_, s)| s)
        .collect();
    let final_added = added
        .into_iter()
        .enumerate()
        .filter(|(i, _)| keep_added[*i])
        .map(|(_, s)| s)
        .collect();
    (final_lost, final_added)
}

fn paths(text: &str) -> Vec<String> {
    static RE_PATH: OnceLock<Regex> = OnceLock::new();
    let re = RE_PATH.get_or_init(|| {
        // 只匹配 ASCII 路径/URL/文件名，避免 Rust 默认 Unicode `\w` 把紧贴 `.md` 前面的中文整句吞成一条路径。
        Regex::new(r"(?i)(?:[a-z]:\\|/|~/|\./)[a-z0-9_./\\-]+|https?://[a-z0-9._~:/?#\[\]@!$&'()*+,;=%-]+|(?-u:\b)[a-z0-9_-]+\.(?:com|cn|org|net|io|dev|ai|py|ts|tsx|js|json|md|exe|dll)(?-u:\b)").unwrap()
    });
    re.find_iter(text).map(|m| m.as_str().to_string()).collect()
}

fn quoted(text: &str) -> Vec<String> {
    static RE_Q: OnceLock<Regex> = OnceLock::new();
    let re = RE_Q.get_or_init(|| Regex::new(r#"[「“"『]([^」”"』]{1,40})[」”"』]"#).unwrap());
    re.captures_iter(text).map(|c| c[1].to_string()).collect()
}

/// 自然整理防护（带音近候选术语放行）：返回不一致原因，空表示通过。
pub fn check_with_terms(
    source: &str,
    polished: &str,
    dictionary: &[String],
    allowed_terms: &[String],
) -> Vec<String> {
    let mut reasons = Vec::new();
    if polished.trim().is_empty() {
        return vec!["输出为空".into()];
    }
    if source == polished {
        return reasons;
    }
    // 缩短按去口癖、折叠口吃后的核心字数算：把「测试测试同一测试同一段话…然后，然后」删干净是整理，不是丢内容。
    // 膨胀仍按原始字数算，拦的是凭空多写。
    let a = source.chars().filter(|c| c.is_alphanumeric() || *c == '_').count();
    let b = polished.chars().filter(|c| c.is_alphanumeric() || *c == '_').count();
    let core_a = content(&spoken(source)).len();
    let core_b = content(&spoken(polished)).len();
    if a >= 10 && ((core_b as f64) < (core_a as f64) * 0.45 || (b as f64) > (a as f64) * 1.35) {
        reasons.push(format!("长度 {a}→{b}"));
    }
    // 本次提示里的「错词→正词」，输出确实用了正词的，先在原文上替换掉再比否定和数字（如「不模态→多模态」）。
    let source = &*apply_hinted_fixes(source, polished, allowed_terms);
    let (loss, del, src_len) = content_loss_detail(source, polished);
    let max_loss = if src_len <= 22 {
        0.36
    } else if src_len <= 60 {
        0.28
    } else {
        0.25
    };
    if loss > max_loss && !(src_len <= 18 && del <= 3) {
        reasons.push(format!("删多了 {:.0}%", loss * 100.0));
    }
    let na = number_set(source);
    let nb = number_set(polished);
    // 改口前说了一半就放弃的数（「从一个二点就…从一个四K屏」里的「二点」），删掉是对的。
    // 只有输出没有新增数字、且丢掉的每个数在原文里都只出现在重起句之前，才放行。
    let only_dropped_abandoned = nb.is_subset(&na)
        && na.difference(&nb).all(|n| abandoned_numbers(source).contains(n));
    if na != nb && !only_dropped_abandoned {
        reasons.push(format!("数字 {na:?}→{nb:?}"));
    }
    let ga = negations(source);
    let gb = negations(polished);
    if ga != gb {
        reasons.push(format!("否定 {ga:?}→{gb:?}"));
    } else {
        let nca = negation_count(source);
        let ncb = negation_count(polished);
        let dropped_all = nca >= 1 && ncb == 0;
        let dropped_distinct = nca > ncb && ncb >= 1 && !only_collapsed_repeated_negation(source, polished);
        let dropped_many = nca >= ncb + 3;
        if ncb > nca
            || ((dropped_all || dropped_distinct || dropped_many)
                && !has_self_correction_cue(source))
        {
            reasons.push(format!("否定次数 {nca}→{ncb}"));
        }
    }
    let (max_run, novel_cnt, novel_ratio) = novel_han_stats(source, polished, allowed_terms);
    if max_run >= 4 || (novel_cnt >= 5 && novel_ratio >= 0.25) {
        reasons.push(format!("中文幻觉 连{max_run}字/共{novel_cnt}({:.0}%)", novel_ratio * 100.0));
    }
    let lb = latin(polished);
    let la = latin_source(source, polished, allowed_terms);
    let (lost, added) = filter_latin_diffs(&la, &lb, allowed_terms);
    if !lost.is_empty() {
        reasons.push(format!("丢了 {lost:?}"));
    }
    if !added.is_empty() {
        reasons.push(format!("多了 {added:?}"));
    }
    let pol_low = polished.to_ascii_lowercase();
    for p in paths(source) {
        if !pol_low.contains(&p.to_ascii_lowercase()) {
            reasons.push(format!("路径 {p}"));
        }
    }
    for q in quoted(source) {
        if !polished.contains(&q) {
            reasons.push(format!("引号 {q}"));
        }
    }
    let src_k = norm_key(source);
    let pol_k = norm_key(polished);
    for w in dictionary {
        let wk = norm_key(w);
        if !wk.is_empty() && src_k.contains(&wk) && !pol_k.contains(&wk) {
            reasons.push(format!("词典词 {w}"));
        }
    }
    reasons
}

pub fn check(source: &str, polished: &str, dictionary: &[String]) -> Vec<String> {
    check_with_terms(source, polished, dictionary, dictionary)
}

fn has_runaway_loop(polished: &str, source: &str) -> bool {
    let p: Vec<char> = polished.chars().filter(|c| !c.is_whitespace()).collect();
    if p.len() < 40 {
        return false;
    }
    let s: String = source.chars().filter(|c| !c.is_whitespace()).collect();
    for period in 10..=40 {
        if p.len() < period * 4 {
            break;
        }
        for i in 0..=p.len() - period * 4 {
            let pat = &p[i..i + period];
            if &p[i + period..i + period * 2] == pat
                && &p[i + period * 2..i + period * 3] == pat
                && &p[i + period * 3..i + period * 4] == pat
            {
                let needle: String = pat.iter().collect::<String>().repeat(4);
                if !s.contains(&needle) {
                    return true;
                }
            }
        }
    }
    false
}

/// 深度润色协议与灾难熔断器（为强推理 API 让路）：
/// 完全信任强模型的语义纠错、数字规范化、英文拼写修复、口语压缩和分段排版；
/// 仅拦截 4 类真正的协议/灾难故障：空输出或极端截断、失控膨胀、越界助手回复、内部标签泄漏/复读循环。
pub fn check_deep(source: &str, raw_content: &str, polished: &str) -> Vec<String> {
    let mut reasons = Vec::new();
    let trimmed = polished.trim();
    if trimmed.is_empty() {
        return vec!["输出为空".into()];
    }
    if source.trim() == trimmed {
        return reasons;
    }

    // 1. 内部提示词标签泄漏
    for tag in ["<input>", "</input>", "<terms>", "</terms>", "<output>", "<think>", "</think>"] {
        if trimmed.contains(tag) {
            reasons.push(format!("泄漏标签 {tag}"));
            break;
        }
    }

    // 2. 越界聊天 / 拒答助手腔（仅在未按协议用 <output> 包裹且原文并非以此开头时拦截）
    if !raw_content.contains("<output>") {
        const CHAT_PREFIXES: &[&str] = &[
            "抱歉，我无法", "抱歉,我无法", "对不起，我无法", "对不起,我无法",
            "作为一个ai", "作为一个人工智能", "我是一个ai", "我是一个人工智能",
            "好的，以下是", "好的,以下是", "以下是整理", "以下是润色", "以下是为您",
            "当然，以下是", "当然,以下是",
        ];
        let low = trimmed.to_lowercase();
        let src_low = source.trim().to_lowercase();
        if CHAT_PREFIXES.iter().any(|p| low.starts_with(p) && !src_low.starts_with(p)) {
            reasons.push("越界助手回复".into());
        }
    }

    // 3. 极端截断 / 失控膨胀（按有效字数，只挡断流丢整段或把口述当提问长篇作答）
    let src_n = source.chars().filter(|c| c.is_alphanumeric()).count();
    let out_n = trimmed.chars().filter(|c| c.is_alphanumeric()).count();
    if src_n >= 60 && out_n < 12 && (out_n as f64) < (src_n as f64) * 0.15 {
        reasons.push(format!("极端截断 {src_n}→{out_n}"));
    } else if src_n >= 6 && (out_n as f64) > (src_n as f64) * 1.65 + 24.0 {
        reasons.push(format!("失控膨胀 {src_n}→{out_n}"));
    }

    // 4. 严重复读循环
    if has_runaway_loop(trimmed, source) {
        reasons.push("输出复读循环".into());
    }

    reasons
}
