//! 个人词典与纠错学习存储：
//! - dict.json：前端分拣页确认的词条，由前端同步过来。
//! - learned.json：纠错学习产生的建议（出现 1 次）和已学到的词（出现 2 次或手动收入）。
//! - 精确别名与可选的英文近音纠正：按首字符检索，统一在原文上选不重叠的片段。见 docs/licenses/hex-vocab.md。
//! - 读音/音近候选检索（candidates_for）：为没有词表提示的 Cohere 识别原文召回词典中读音/拼写相近的术语，交给本地 Qwen3.5-4B 或深度润色模型结合上下文纠正。

use std::collections::{HashMap, HashSet};
use std::sync::{OnceLock, RwLock};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

mod safety;
mod sound_alike;
#[cfg(test)]
mod coverage;
pub(crate) use safety::joined as joined_literal;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct AliasEntry {
    pub canonical: String,
    #[serde(default)]
    pub aliases: Vec<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct Suggestion {
    pub wrong: String,
    pub right: String,
    pub count: u32,
    pub last: String,
    #[serde(default)]
    pub app: String,
    #[serde(default)]
    pub review: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct LearnedEntry {
    pub canonical: String,
    #[serde(default)]
    pub aliases: Vec<String>,
    #[serde(default)]
    pub added: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(default)]
pub struct LearnedStore {
    pub suggestions: Vec<Suggestion>,
    pub learned: Vec<LearnedEntry>,
}

// ------------------------------------------------------------------ 匹配器

#[derive(Clone, Debug)]
enum Token {
    Char(char),
    OptSep,
    OptSpace,
}

#[derive(Clone, Debug)]
struct Pattern {
    first: char,
    tokens: Vec<Token>,
    head_word: bool,
    tail_word: bool,
    standard: bool,
    canonical: String,
}

struct Patch<'a> {
    range: std::ops::Range<usize>,
    canonical: &'a str,
    sound: bool,
}

fn is_sep(c: char) -> bool {
    matches!(c, ' ' | '\t' | '-' | '_')
}

fn is_han(c: char) -> bool {
    matches!(
        c as u32,
        0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xF900..=0xFAFF | 0x20000..=0x2FA1F | 0x30000..=0x323AF
    )
}

fn fold_char(c: char) -> char {
    if c.is_ascii() {
        c.to_ascii_lowercase()
    } else {
        c.to_lowercase().next().unwrap_or(c)
    }
}

fn compile_pattern(form: &str, canonical: &str) -> Option<Pattern> {
    let form = form.trim();
    let standard = form == canonical;
    if !standard && safety::alias_error(form, canonical).is_some() { return None; }
    let chars: Vec<char> = form.trim().chars().collect();
    if chars.is_empty() || form.contains(['\r', '\n']) || canonical.contains(['\r', '\n']) {
        return None;
    }
    let mut tokens = Vec::with_capacity(chars.len() * 2);
    let mut first_char: Option<char> = None;
    for (i, &c) in chars.iter().enumerate() {
        if is_sep(c) && i > 0 && i + 1 < chars.len() {
            if !matches!(tokens.last(), Some(Token::OptSep)) {
                tokens.push(Token::OptSep);
            }
            continue;
        }
        let fc = fold_char(c);
        if first_char.is_none() {
            first_char = Some(fc);
        }
        tokens.push(Token::Char(fc));
        if let Some(&next) = chars.get(i + 1) {
            if !is_sep(next) && is_han(c) != is_han(next) {
                tokens.push(Token::OptSpace);
            }
        }
    }
    let first = first_char?;
    Some(Pattern {
        first,
        head_word: safety::word_char(chars[0]),
        tail_word: safety::word_char(*chars.last().unwrap()),
        standard,
        tokens,
        canonical: canonical.to_string(),
    })
}

impl Pattern {
    fn match_at(&self, chars: &[char], start: usize) -> Option<usize> {
        if start > 0 && self.head_word && safety::word_char(chars[start - 1]) {
            return None;
        }
        let mut pos = start;
        for tok in &self.tokens {
            match *tok {
                Token::Char(want) => {
                    if pos >= chars.len() || fold_char(chars[pos]) != want {
                        return None;
                    }
                    pos += 1;
                }
                Token::OptSep => {
                    while pos < chars.len() && is_sep(chars[pos]) {
                        pos += 1;
                    }
                }
                Token::OptSpace => {
                    while pos < chars.len() && matches!(chars[pos], ' ' | '\t') {
                        pos += 1;
                    }
                }
            }
        }
        let len = pos - start;
        if len == 0 {
            return None;
        }
        if pos < chars.len() && self.tail_word && safety::word_char(chars[pos]) {
            return None;
        }
        Some(len)
    }
}

/// 用于音近候选检索的拉丁词索引项。
#[derive(Clone, Debug)]
struct PhoneticTerm {
    canonical: String,
    /// 小写去分隔符的纯拉丁数字串（如 "cloudatlas"）
    compact: String,
    /// 紧凑英语发音骨架（合并同音辅音、去中间元音）
    skeleton: String,
}

fn ascii_compact(s: &str) -> String {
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

pub(crate) fn levenshtein_ascii(a: &str, b: &str) -> usize {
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

/// 同一探针要对比整本词典。64 字节内用 Myers 位向量精确计算编辑距离，
/// 较长的单词走原来的动态规划，避免截断、改变召回门槛或打乱同分顺序。
struct AsciiProbe<'a> {
    pattern: &'a str,
    masks: [u64; 128],
}

impl<'a> AsciiProbe<'a> {
    fn new(pattern: &'a str) -> Self {
        let mut masks = [0; 128];
        for (i, c) in pattern.bytes().take(64).enumerate() {
            masks[c as usize] |= 1u64 << i;
        }
        Self { pattern, masks }
    }

    fn distance(&self, term: &str) -> usize {
        let mut score = self.pattern.len();
        if score == 0 { return term.len(); }
        if score > 64 { return levenshtein_ascii(self.pattern, term); }
        let last = 1u64 << (score - 1);
        let (mut pos, mut neg) = (!0u64, 0u64);
        for c in term.bytes() {
            let eq = self.masks[c as usize];
            let xv = eq | neg;
            let xh = (((eq & pos).wrapping_add(pos)) ^ pos) | eq;
            let ph = neg | !(xh | pos);
            let mh = pos & xh;
            score += usize::from(ph & last != 0);
            score -= usize::from(mh & last != 0);
            let ph = (ph << 1) | 1;
            let mh = mh << 1;
            pos = mh | !(xv | ph);
            neg = ph & xv;
        }
        score
    }
}

fn extract_latin_probes(text: &str) -> Vec<String> {
    // Never let a URL, file, or two words separated by Han prose manufacture
    // a fake "nearby" term for the optional language-model prompt.
    static WORDS: OnceLock<regex::Regex> = OnceLock::new();
    let words = WORDS.get_or_init(|| regex::Regex::new("[A-Za-z0-9]+").unwrap());
    let mut protected = crate::text::protected_ranges(text).into_iter().peekable();
    let mut probes = Vec::new();
    let mut seen = HashSet::new();
    let mut previous: Option<(usize, String)> = None;
    for word in words.find_iter(text) {
        let (start, end) = (word.start(), word.end());
        while protected.next_if(|r| r.end <= start).is_some() {}
        if protected.peek().is_some_and(|r| r.start < end)
            || safety::joined(text, start, end)
            || text[..start].chars().next_back().is_some_and(safety::word_char)
            || text[end..].chars().next().is_some_and(safety::word_char)
        { previous = None; continue; }
        let part = word.as_str().to_ascii_lowercase();
        if let Some((prev_end, prev)) = previous {
            if text[prev_end..start].chars().all(|c| matches!(c, ' ' | '\t'))
                && (4..=24).contains(&(part.len() + prev.len())) {
                let pair = prev + &part;
                if seen.insert(pair.clone()) { probes.push(pair); }
            }
        }
        if part.len() >= 3 && seen.insert(part.clone()) {
            probes.push(part.clone());
        }
        previous = Some((end, part));
    }
    probes
}

#[derive(Default)]
pub struct Matcher {
    patterns: Vec<Pattern>,
    by_first: HashMap<char, Vec<usize>>,
    canonicals: HashSet<String>,
    phonetic_terms: Vec<PhoneticTerm>,
    sounds: sound_alike::Index,
}

impl Matcher {
    pub fn build(entries: &[AliasEntry]) -> Self {
        Self::with_sounds(entries, false)
    }

    fn with_sounds(entries: &[AliasEntry], enabled: bool) -> Self {
        let mut patterns = Vec::new();
        let mut by_first: HashMap<char, Vec<usize>> = HashMap::new();
        let mut canonicals = HashSet::new();
        let mut phonetic_terms = Vec::new();
        let mut seen_ph = HashSet::new();

        for e in entries {
            let can = e.canonical.trim();
            if can.is_empty() {
                continue;
            }
            canonicals.insert(norm_key(can));

            let compact = ascii_compact(can);
            if compact.len() >= 4 && compact.chars().any(|c| c.is_ascii_alphabetic()) && seen_ph.insert(compact.clone()) {
                let skeleton = phonetic_skeleton(&compact);
                if skeleton.len() >= 2 {
                    phonetic_terms.push(PhoneticTerm {
                        canonical: can.to_string(),
                        compact,
                        skeleton,
                    });
                }
            }

            if let Some(p) = compile_pattern(can, can) {
                let idx = patterns.len();
                by_first.entry(p.first).or_default().push(idx);
                patterns.push(p);
            }
            for a in &e.aliases {
                if let Some(p) = compile_pattern(a, can) {
                    let idx = patterns.len();
                    by_first.entry(p.first).or_default().push(idx);
                    patterns.push(p);
                }
            }
        }
        Self {
            patterns,
            by_first,
            canonicals,
            phonetic_terms,
            sounds: if enabled { sound_alike::Index::build(entries) } else { Default::default() },
        }
    }

    // Select against the immutable original. Canonicals protect themselves
    // first, then the longest exact alias wins. An equal-rank collision reserves
    // its source bytes so a shorter match or the optional pass cannot guess.
    fn patches<'a>(&'a self, text: &str) -> Vec<Patch<'a>> {
        if self.patterns.is_empty() || text.is_empty() { return Vec::new(); }
        let chars: Vec<_> = text.chars().collect();
        let offsets: Vec<_> = text.char_indices().map(|(i, _)| i)
            .chain(std::iter::once(text.len())).collect();
        let mut locked = vec![false; text.len()];
        for range in crate::text::protected_ranges(text) {
            locked[range].fill(true);
        }
        let mut candidates = Vec::new();
        for (i, &c) in chars.iter().enumerate() {
            let Some(indices) = self.by_first.get(&fold_char(c)) else { continue; };
            let start = offsets[i];
            if locked[start] { continue; }
            for &idx in indices {
                let pattern = &self.patterns[idx];
                let Some(len) = pattern.match_at(&chars, i) else { continue; };
                let end = offsets[i+len];
                let raw = &text[start..end];
                if locked[start..end].contains(&true)
                    || safety::joined(text, start, end)
                    || (raw.contains('_') && !raw.eq_ignore_ascii_case(&pattern.canonical))
                { continue; }
                candidates.push((!pattern.standard, std::cmp::Reverse(len), start, end, pattern.canonical.as_str()));
            }
        }

        candidates.sort_unstable();
        let mut chosen = Vec::new();
        let mut iter = candidates.into_iter().peekable();
        while let Some((rank, len, start, end, target)) = iter.next() {
            let mut canonical = Some(target);
            while let Some(other) = iter.next_if(|c| (c.0, c.1, c.2) == (rank, len, start)) {
                if other.4 != target { canonical = None; }
            }
            if locked[start..end].contains(&true) { continue; }
            locked[start..end].fill(true);
            if let Some(canonical) = canonical {
                chosen.push(Patch { range: start..end, canonical, sound: false });
            }
        }
        self.sounds.append(text, &locked, &mut chosen);
        chosen.sort_unstable_by_key(|p| p.range.start);
        chosen
    }

    /// Returns the corrected text and unique terms in their first-use order.
    pub fn apply(&self, text: &str) -> (String, Vec<String>) {
        let mut out = String::with_capacity(text.len());
        let mut hits = Vec::new();
        let mut seen = HashSet::new();
        let mut cursor = 0;
        for patch in self.patches(text) {
            let can = patch.canonical;
            out.push_str(&text[cursor..patch.range.start]);
            out.push_str(can);
            if seen.insert(can) { hits.push(can.to_owned()); }
            cursor = patch.range.end;
        }
        out.push_str(&text[cursor..]);
        (out, hits)
    }

    fn preview(&self, text: &str) -> Vec<PreviewPart> {
        let mut parts = Vec::new();
        let mut cursor = 0;
        for patch in self.patches(text) {
            if cursor < patch.range.start {
                parts.push(PreviewPart {
                    text: text[cursor..patch.range.start].to_owned(), hit: None, sound: false,
                });
            }
            cursor = patch.range.end;
            parts.push(PreviewPart {
                text: text[patch.range].to_owned(),
                hit: Some(patch.canonical.to_owned()),
                sound: patch.sound,
            });
        }
        if cursor < text.len() {
            parts.push(PreviewPart { text: text[cursor..].to_owned(), hit: None, sound: false });
        }
        parts
    }

    /// 为润色模型召回本段可能被 Cohere 写歪的词典候选术语（最多 max_terms 条）。
    pub fn candidates_for(&self, text: &str, max_terms: usize) -> Vec<String> {
        if self.phonetic_terms.is_empty() || text.is_empty() || max_terms == 0 {
            return Vec::new();
        }
        let probes = extract_latin_probes(text);
        if probes.is_empty() {
            return Vec::new();
        }
        let mut scores = vec![0.0f32; self.phonetic_terms.len()];
        for probe in &probes {
            let psk = phonetic_skeleton(probe);
            let spelling = AsciiProbe::new(probe);
            let sound = AsciiProbe::new(&psk);
            for (term, best) in self.phonetic_terms.iter().zip(&mut scores) {
                let len_max = probe.len().max(term.compact.len()) as f32;
                let len_diff = probe.len().abs_diff(term.compact.len());
                if *best >= 1.0 || (len_diff > 4 && len_diff as f32 / len_max > 0.45) {
                    continue;
                }
                let sim = 1.0 - spelling.distance(&term.compact) as f32 / len_max;
                // 字面相似度不足时，只有长度至少 3 且相差至多 1 的发音骨架可能入选。
                if sim < 0.45 || (sim < 0.62 && (term.skeleton.len() < 3 || psk.len() < 3
                    || psk.len().abs_diff(term.skeleton.len()) > 1)) {
                    continue;
                }
                let sk_edit = sound.distance(&term.skeleton);
                if sim >= 0.62 || sk_edit <= 1 {
                    let sk_max = psk.len().max(term.skeleton.len()).max(1) as f32;
                    let sk_sim = 1.0 - sk_edit as f32 / sk_max;
                    *best = best.max(sim * 0.55 + sk_sim * 0.45);
                }
            }
        }
        let mut scored: Vec<_> = self.phonetic_terms.iter().zip(scores)
            .filter(|(_, score)| *score > 0.0)
            .map(|(term, score)| (score, term.canonical.as_str()))
            .collect();
        scored.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
        let mut out = Vec::with_capacity(max_terms.min(scored.len()));
        let mut seen = HashSet::new();
        for (_, can) in scored {
            if seen.insert(can) {
                out.push(can.to_string());
                if out.len() >= max_terms {
                    break;
                }
            }
        }
        out
    }

    pub fn is_canonical(&self, s: &str) -> bool {
        self.canonicals.contains(&norm_key(s))
    }

    // Never steal an existing alias or teach over a canonical. Test the same
    // separator and case variants as the live matcher, not just string equality.
    fn conflicts(&self, wrong: &str, right: &str) -> bool {
        let chars: Vec<_> = wrong.chars().collect();
        let Some(&first) = chars.first() else { return false; };
        let target = norm_key(right);
        self.by_first.get(&fold_char(first)).into_iter().flatten().any(|&idx| {
            let p = &self.patterns[idx];
            p.match_at(&chars, 0) == Some(chars.len()) && norm_key(&p.canonical) != target
        })
    }
}

// ------------------------------------------------------------------ 全局状态与持久化

pub fn norm_key(s: &str) -> String {
    s.chars()
        .filter(|c| !c.is_whitespace())
        .map(fold_char)
        .collect()
}

fn now_iso() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
        + 8 * 3600;
    let days = secs.div_euclid(86400);
    let rem = secs.rem_euclid(86400);
    let hh = rem / 3600;
    let mm = (rem % 3600) / 60;
    let z = days + 719468;
    let era = z.div_euclid(146097);
    let doe = (z - era * 146097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!("{y:04}-{m:02}-{d:02} {hh:02}:{mm:02}")
}

#[derive(Clone, Default, Serialize, Deserialize)]
pub struct Decisions {
    accept: HashMap<String, bool>,
    canonical: HashMap<String, String>,
    #[serde(default)]
    sound_alike: bool,
}

#[derive(Serialize, Deserialize)]
struct DictionaryFile {
    entries: Vec<AliasEntry>,
    decisions: Decisions,
}

#[derive(Serialize)]
pub struct PreviewPart {
    text: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    hit: Option<String>,
    sound: bool,
}

pub fn preview(text: &str) -> Vec<PreviewPart> {
    cell().read().unwrap().matcher.preview(text)
}

#[derive(Default)]
struct State {
    decisions: Option<Decisions>,
    load_error: Option<String>,
    base: Vec<AliasEntry>,
    learned: LearnedStore,
    matcher: Matcher,
}

impl State {
    fn snapshot(&self, entries: Vec<AliasEntry>, decisions: Decisions) -> DictionaryFile {
        // Older snapshots may contain enabled terms that do not ship with
        // today's starter list. A sound-only switch must not replace them.
        let toggle_only = self.decisions.as_ref().is_some_and(|old| {
            old.sound_alike != decisions.sound_alike
                && old.accept == decisions.accept && old.canonical == decisions.canonical
        });
        DictionaryFile {
            entries: if toggle_only { self.base.clone() } else { entries },
            decisions,
        }
    }

    fn rebuild(&mut self) {
        let mut all = self.learned.learned.iter().map(|l| AliasEntry {
            canonical: l.canonical.clone(), aliases: l.aliases.clone(),
        }).collect::<Vec<_>>();
        all.extend(self.base.iter().cloned());
        // 已保存的词典是旧版快照，启动时不会重新分拣。只在内存中补齐新版别名，
        // 保留学词和用户指定写法的优先级，不重写分拣记录。
        #[derive(Deserialize)]
        struct Seed { entries: Vec<AliasEntry> }
        let seed: Seed = serde_json::from_str(include_str!("../../src/data/seed-aliases.json"))
            .expect("内置别名格式错误");
        for mut entry in seed.entries {
            entry.aliases.retain(|alias| !all.iter().any(|e| e.aliases.contains(alias)));
            if !entry.aliases.is_empty() || !all.iter().any(|e| e.canonical == entry.canonical) {
                all.push(entry);
            }
        }
        // Starter aliases are also present in older snapshots. Reusing the
        // user's chosen spelling must not create a competing canonical.
        if let Some(decisions) = &self.decisions {
            for e in &mut all {
                let key = norm_key(&e.canonical).replace(['-', '_'], "");
                if let Some(preferred) = decisions.canonical.get(&key) {
                    if !preferred.is_empty() && norm_key(preferred).replace(['-', '_'], "") == key && e.canonical != *preferred {
                        e.aliases.push(std::mem::replace(&mut e.canonical, preferred.clone()));
                    }
                }
            }
        }
        let sounds = self.decisions.as_ref().is_some_and(|d| d.sound_alike);
        self.matcher = Matcher::with_sounds(&all, sounds);
    }
}

static STATE: OnceLock<RwLock<State>> = OnceLock::new();

fn cell() -> &'static RwLock<State> {
    STATE.get_or_init(|| RwLock::new(State::default()))
}

fn read_json<T: serde::de::DeserializeOwned>(name: &str) -> Result<Option<T>, String> {
    match std::fs::read(crate::config::dir().join(name)) {
        Ok(data) => serde_json::from_slice(&data).map(Some).map_err(|e| format!("{name} 格式异常：{e}")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("{name} 读取失败：{e}")),
    }
}

pub fn init() {
    let mut st = cell().write().unwrap();
    let loaded = (|| -> Result<(), String> {
        if let Some(file) = read_json::<DictionaryFile>("dictionary-v2.json")? {
            st.base = file.entries;
            st.decisions = Some(file.decisions);
        } else {
            st.base = read_json("dict.json")?.unwrap_or_default();
        }
        st.learned = read_json("learned.json")?.unwrap_or_default();
        Ok(())
    })();
    st.load_error = loaded.err();
    st.rebuild();
}

// All writers hold STATE's write lock. Publish the in-memory version only
// after the file in the same directory has been flushed and replaced.
fn replace_json(name: &str, value: &impl Serialize) -> Result<(), String> {
    use std::io::Write;
    let dest = crate::config::dir().join(name);
    let temp = dest.with_extension("json.tmp");
    let bytes = serde_json::to_vec_pretty(value).map_err(|e| e.to_string())?;
    let write = || -> std::io::Result<()> {
        let mut file = std::fs::File::create(&temp)?;
        file.write_all(&bytes)?;
        file.sync_all()?;
        drop(file);
        std::fs::rename(&temp, &dest)
    };
    write().map_err(|e| format!("无法保存 {name}：{e}"))
}

impl State {
    fn ensure_loaded(&self) -> Result<(), String> {
        match &self.load_error {
            Some(e) => Err(e.clone()),
            None => Ok(()),
        }
    }

    fn commit_learned(&mut self, next: LearnedStore) -> Result<(), String> {
        self.ensure_loaded()?;
        replace_json("learned.json", &next)?;
        let changed = self.learned.learned != next.learned;
        self.learned = next;
        if changed { self.rebuild(); }
        Ok(())
    }
}

#[derive(Serialize)]
pub struct StoredDictionary {
    pub entries: Vec<AliasEntry>,
    pub decisions: Option<Decisions>,
}

pub fn get_decisions() -> Result<Option<Decisions>, String> {
    let st = cell().read().unwrap();
    st.ensure_loaded()?;
    Ok(st.decisions.clone())
}

pub fn get_dictionary() -> Result<StoredDictionary, String> {
    let st = cell().read().unwrap();
    st.ensure_loaded()?;
    Ok(StoredDictionary {
        entries: st.base.clone(),
        decisions: st.decisions.clone(),
    })
}

pub fn set_dictionary(entries: Vec<AliasEntry>, decisions: Decisions) -> Result<(), String> {
    let mut st = cell().write().unwrap();
    st.ensure_loaded()?;
    let file = st.snapshot(entries, decisions);
    replace_json("dictionary-v2.json", &file)?;
    let rebuild = st.decisions.as_ref().is_none_or(|old| {
        old.sound_alike != file.decisions.sound_alike || old.canonical != file.decisions.canonical
    });
    st.decisions = Some(file.decisions);
    // 忽略一个原本就未启用的待分拣词时，只保存决定，不重建索引。
    if st.base != file.entries || rebuild {
        st.base = file.entries;
        st.rebuild();
    }
    Ok(())
}

pub fn apply(text: &str) -> (String, Vec<String>) {
    cell().read().unwrap().matcher.apply(text)
}

pub fn candidates_for(text: &str, max_terms: usize) -> Vec<String> {
    cell().read().unwrap().matcher.candidates_for(text, max_terms)
}

pub fn is_canonical(word: &str) -> bool {
    cell().read().unwrap().matcher.is_canonical(word)
}

pub fn get_learned() -> LearnedStore {
    cell().read().unwrap().learned.clone()
}

pub fn record_correction(wrong: &str, right: &str, app: &str, auto: bool) -> Result<(bool, Option<String>), String> {
    let mut st = cell().write().unwrap();
    let mut next = st.learned.clone();
    let eligible = auto && !st.matcher.is_canonical(wrong) && !st.matcher.conflicts(wrong, right);
    let changed = note_correction(&mut next, wrong, right, app, eligible);
    if changed.0 {
        st.commit_learned(next)?;
    }
    Ok(changed)
}

fn note_correction(next: &mut LearnedStore, wrong: &str, right: &str, app: &str, auto: bool) -> (bool, Option<String>) {
    let wrong = wrong.trim();
    let right = right.trim();
    let wk = norm_key(wrong);
    let rk = norm_key(right);
    if wk.is_empty() || rk.is_empty() || wrong == right || safety::alias_error(wrong, right).is_some() {
        return (false, None);
    }
    if next.learned.iter().any(|l| l.canonical == right &&
        (norm_key(&l.canonical) == wk || l.aliases.iter().any(|a| norm_key(a) == wk))) {
        return (false, None);
    }
    let ts = now_iso();
    let pos = next.suggestions.iter().position(|s| norm_key(&s.wrong) == wk && norm_key(&s.right) == rk);
    let previous = pos.map(|i| next.suggestions.remove(i));
    let count = previous.as_ref().map_or(1, |s| s.count.saturating_add(1));
    let mut review = !auto || !safety::may_promote(wrong, right) || previous.is_some_and(|s| s.review);
    for other in &mut next.suggestions {
        if norm_key(&other.wrong) == wk {
            other.review = true;
            review = true;
        }
    }
    if !review && count >= 2 {
        promote_into_learned(&mut next.learned, right, wrong, &ts);
        return (true, Some(right.to_owned()));
    }
    next.suggestions.insert(0, Suggestion {
        wrong: wrong.to_owned(), right: right.to_owned(), count, last: ts, app: app.to_owned(), review,
    });
    next.suggestions.truncate(200);
    (true, None)
}

fn promote_into_learned(list: &mut Vec<LearnedEntry>, canonical: &str, alias: &str, added: &str) {
    let ck = norm_key(canonical);
    // A split spelling ("open code") is useful even though its whitespace-
    // insensitive key equals "OpenCode". Do not discard it on save.
    let ak = alias.to_lowercase();
    let same = ak == canonical.to_lowercase();
    if let Some(existing) = list.iter_mut().find(|l| norm_key(&l.canonical) == ck) {
        if !ak.is_empty() && !existing.aliases.iter().any(|a| a.to_lowercase() == ak) && !same {
            existing.aliases.push(alias.to_string());
        }
        return;
    }
    let aliases = if ak.is_empty() || same { Vec::new() } else { vec![alias.to_string()] };
    list.insert(
        0,
        LearnedEntry {
            canonical: canonical.to_string(),
            aliases,
            added: added.to_string(),
        },
    );
}

pub fn accept_suggestion(wrong: &str, right: &str) -> Result<LearnedStore, String> {
    save_alias(wrong, right, None)
}

pub fn save_alias(wrong: &str, right: &str, previous: Option<&str>) -> Result<LearnedStore, String> {
    let mut st = cell().write().unwrap();
    let next = edited_store(&st, wrong, right, previous)?;
    st.commit_learned(next)?;
    Ok(st.learned.clone())
}

fn edited_store(st: &State, wrong: &str, right: &str, previous: Option<&str>) -> Result<LearnedStore, String> {
    let wrong = wrong.trim();
    let right = right.trim();
    if right.is_empty() || right.chars().count() > 80 || wrong.chars().count() > 80
        || right.contains(['\n', '\r']) || wrong.contains(['\n', '\r']) {
        return Err("请填写 1–80 字的标准写法，限一行".into());
    }
    if let Some(message) = safety::alias_error(wrong, right) {
        return Err(message.into());
    }
    if st.matcher.conflicts(wrong, right) {
        return Err("这个写法已有对应词条，换一个更完整的别名或先编辑原词条".into());
    }
    let mut next = st.learned.clone();
    if let Some(old) = previous {
        let word = next.learned.iter_mut().find(|w| w.canonical == right && w.aliases.iter().any(|a| a == old))
            .ok_or("原别名已变化，请重新选择")?;
        word.aliases.retain(|alias| alias != old);
    }
    let wk = norm_key(wrong);
    next.suggestions.retain(|s| norm_key(&s.wrong) != wk);
    promote_into_learned(&mut next.learned, right, wrong, &now_iso());
    Ok(next)
}

pub fn dismiss_suggestion(wrong: &str, right: &str) -> Result<LearnedStore, String> {
    let mut st = cell().write().unwrap();
    let mut next = st.learned.clone();
    let (wk, rk) = (norm_key(wrong), norm_key(right));
    next.suggestions.retain(|s| norm_key(&s.wrong) != wk || norm_key(&s.right) != rk);
    st.commit_learned(next)?;
    Ok(st.learned.clone())
}

pub fn remove_learned(canonical: &str) -> Result<LearnedStore, String> {
    let mut st = cell().write().unwrap();
    let mut next = st.learned.clone();
    let ck = norm_key(canonical);
    next.learned.retain(|l| norm_key(&l.canonical) != ck);
    st.commit_learned(next)?;
    Ok(st.learned.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seed_updates_reach_existing_dictionaries() {
        let mut state = State::default();
        state.base.push(AliasEntry { canonical: "Markdown".into(), aliases: vec!["mdformat".into()] });
        state.rebuild();
        assert_eq!(state.matcher.apply("导出 mark down 格式").0, "导出 Markdown 格式");
        assert_eq!(state.matcher.apply("用 mdformat 排版").0, "用 Markdown 排版");
        assert_eq!(state.base[0].aliases, ["mdformat"]);
        assert_eq!(state.matcher.apply("Tablet 和普通单词").0, "Tablet 和普通单词");
        assert!(state.matcher.candidates_for("使用 typescrpt", 12).contains(&"TypeScript".to_owned()));
    }

    #[test]
    fn alias_matches_selfcheck_cases() {
        let entries = vec![
            AliasEntry { canonical: "GitHub".into(), aliases: vec!["git hub".into()] },
            AliasEntry { canonical: "TypeScript".into(), aliases: vec!["type script".into()] },
            AliasEntry { canonical: "DeepSeek-V4-Flash".into(), aliases: vec![] },
            AliasEntry { canonical: "NuGet".into(), aliases: vec![] },
            AliasEntry { canonical: "pi".into(), aliases: vec![] },
            AliasEntry { canonical: "Tauri".into(), aliases: vec![] },
            AliasEntry { canonical: "示例 项目".into(), aliases: vec![] },
            AliasEntry { canonical: "Sample_Output".into(), aliases: vec![] },
            AliasEntry { canonical: "Visual Studio".into(), aliases: vec!["vs studio".into()] },
        ];
        let m = Matcher::build(&entries);
        let cases = [
            ("使用 type script 和 git hub", "使用 TypeScript 和 GitHub"),
            ("打开 nuget，安装 deepseek-v4 flash", "打开 NuGet，安装 DeepSeek-V4-Flash"),
            ("API 和 pipeline 不该命中 pi，tauri 应该改成 Tauri", "API 和 pipeline 不该命中 pi，Tauri 应该改成 Tauri"),
            ("示例项目 和 sample_output 都要命中", "示例 项目 和 Sample_Output 都要命中"),
            ("visual studio 要整体命中，visual studioX 不该命中", "Visual Studio 要整体命中，visual studioX 不该命中"),
            ("用 vs studio 编译", "用 Visual Studio 编译"),
        ];
        for (inp, want) in cases {
            let (got, _) = m.apply(inp);
            assert_eq!(got, want, "input={inp}");
        }
    }

    #[test]
    fn bit_distances_match_reference_at_word_boundaries() {
        let mut seed = 1u32;
        let mut word = |n| (0..n).map(|_| {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            (b'a' + (seed >> 29) as u8) as char
        }).collect::<String>();
        for n in [0, 1, 2, 4, 13, 33, 63, 64, 65, 110] {
            for m in 0..=80 {
                let (a, b) = (word(n), word(m));
                let probe = super::AsciiProbe::new(&a);
                assert_eq!(probe.distance(&b), super::levenshtein_ascii(&a, &b));
                assert_eq!(probe.distance(&a), 0);
            }
        }
    }

    #[test]
    fn phonetic_candidates_recall_misheard_terms() {
        let entries = vec![
            AliasEntry { canonical: "Typeless".into(), aliases: vec![] },
            AliasEntry { canonical: "CloudAtlas".into(), aliases: vec![] },
            AliasEntry { canonical: "SoundRelay".into(), aliases: vec![] },
            AliasEntry { canonical: "Liquid Glass".into(), aliases: vec![] },
            AliasEntry { canonical: "Antigravity".into(), aliases: vec![] },
        ];
        let m = Matcher::build(&entries);
        let cands = m.candidates_for("打开 cloudatles 对比 typress 和 soundrealy 的 liquid class 效果", 10);
        assert!(cands.contains(&"CloudAtlas".to_string()), "cands={cands:?}");
        assert!(cands.contains(&"Typeless".to_string()), "cands={cands:?}");
        assert!(cands.contains(&"SoundRelay".to_string()), "cands={cands:?}");
        assert!(cands.contains(&"Liquid Glass".to_string()), "cands={cands:?}");
        assert!(!cands.contains(&"Antigravity".to_string()), "unrelated term should not be recalled");
    }

    #[test]
    fn second_correction_survives_serialization_and_replaces_next_dictation() {
        let mut store = LearnedStore::default();
        assert_eq!(note_correction(&mut store, "tabless", "Typeless", "test", true), (true, None));
        assert!(store.learned.is_empty());
        let mut restored: LearnedStore = serde_json::from_slice(&serde_json::to_vec(&store).unwrap()).unwrap();
        assert_eq!(note_correction(&mut restored, "TABLess", "Typeless", "test", true).1.as_deref(), Some("Typeless"));
        let mut state = State { learned: restored, ..Default::default() };
        state.rebuild();
        assert_eq!(state.matcher.apply("试一下 tabless").0, "试一下 Typeless");
        for _ in 0..3 { note_correction(&mut store, "扁肉", "扁食", "test", false); }
        assert!(store.learned.is_empty());
    }
}
