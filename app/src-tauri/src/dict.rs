//! 个人词典与纠错学习存储：
//! - dictionary-v2.json：前端分拣页确认的词条和分拣决定，由前端同步过来（旧的 dict.json 只在没有 v2 时回退读取）。
//! - learned.json：纠错学习产生的待确认建议和已学到的词（规则见 docs/decisions.md「学词」）。
//! - 别名匹配器：按首字符建哈希索引（O(N) 而非 O(N×M)），拉丁整词不分大小写、空格/连字符/下划线可有可无、中文按子串、同位置取最长。
//! - 读音/音近候选检索（candidates_for）：为没有词表提示的 Cohere 识别原文召回词典中读音/拼写相近的术语，作为 `<terms>` 交给云端整理结合上下文纠正。

use std::collections::{HashMap, HashSet};
use std::sync::{OnceLock, RwLock};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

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
    OptSep,   // [\s\-_]*
    OptSpace, // \s*
}

#[derive(Clone, Debug)]
struct Pattern {
    first: char,
    tokens: Vec<Token>,
    head_word: bool,
    tail_word: bool,
    canonical: String,
}

fn is_word_char(c: char) -> bool {
    c.is_ascii_alphanumeric()
}

fn is_sep(c: char) -> bool {
    c.is_whitespace() || c == '-' || c == '_'
}

fn is_han(c: char) -> bool {
    matches!(
        c as u32,
        0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xF900..=0xFAFF | 0x20000..=0x2FA1F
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
    let chars: Vec<char> = form.trim().chars().collect();
    if chars.is_empty() {
        return None;
    }
    let mut tokens = Vec::with_capacity(chars.len() * 2);
    let mut first_char: Option<char> = None;
    for (i, &c) in chars.iter().enumerate() {
        if is_sep(c) {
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
        head_word: is_word_char(chars[0]),
        tail_word: is_word_char(*chars.last().unwrap()),
        tokens,
        canonical: canonical.to_string(),
    })
}

impl Pattern {
    fn match_at(&self, chars: &[char], start: usize) -> Option<usize> {
        if self.head_word && start > 0 && is_word_char(chars[start - 1]) {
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
                    while pos < chars.len() && chars[pos].is_whitespace() {
                        pos += 1;
                    }
                }
            }
        }
        let len = pos - start;
        if len == 0 {
            return None;
        }
        if self.tail_word && pos < chars.len() && is_word_char(chars[pos]) {
            return None;
        }
        Some(len)
    }
}

/// 用于音近候选检索的拉丁词索引项。
#[derive(Clone, Debug)]
struct PhoneticTerm {
    canonical: String,
    /// 小写去分隔符的纯拉丁数字串（如 "zeppbridge"）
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
    let mut words: Vec<String> = Vec::new();
    let mut cur = String::new();
    for ch in text.chars() {
        if ch.is_ascii_alphanumeric() {
            cur.push(ch.to_ascii_lowercase());
        } else if !cur.is_empty() {
            words.push(std::mem::take(&mut cur));
        }
    }
    if !cur.is_empty() {
        words.push(cur);
    }
    let mut probes = Vec::with_capacity(words.len() * 2);
    let mut seen = HashSet::new();
    for i in 0..words.len() {
        if words[i].len() >= 3 && seen.insert(words[i].clone()) {
            probes.push(words[i].clone());
        }
        if i + 1 < words.len() {
            let pair = format!("{}{}", words[i], words[i + 1]);
            if pair.len() >= 4 && pair.len() <= 24 && seen.insert(pair.clone()) {
                probes.push(pair);
            }
        }
    }
    probes
}

#[derive(Default)]
pub struct Matcher {
    patterns: Vec<Pattern>,
    by_first: HashMap<char, Vec<usize>>,
    canonicals: HashSet<String>,
    phonetic_terms: Vec<PhoneticTerm>,
}

impl Matcher {
    pub fn build(entries: &[AliasEntry]) -> Self {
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
        }
    }

    fn best_at<'a>(&'a self, chars: &[char], i: usize) -> Option<(usize, &'a str)> {
        let mut best = None;
        for &idx in self.by_first.get(&fold_char(chars[i]))? {
            let pattern = &self.patterns[idx];
            if let Some(len) = pattern.match_at(chars, i) {
                if len > 0 && best.is_none_or(|(old_len, _)| len > old_len) {
                    best = Some((len, pattern.canonical.as_str()));
                }
            }
        }
        best
    }

    /// 返回（替换后的文本，命中的标准写法去重列表）。按首字符哈希检索，复杂度 O(text_len)。
    pub fn apply(&self, text: &str) -> (String, Vec<String>) {
        if self.patterns.is_empty() || text.is_empty() {
            return (text.to_string(), Vec::new());
        }
        let chars: Vec<char> = text.chars().collect();
        let mut out = String::with_capacity(text.len());
        let mut hits = Vec::new();
        let mut seen = HashSet::new();
        let mut i = 0;
        while i < chars.len() {
            if let Some((len, can)) = self.best_at(&chars, i) {
                out.push_str(can);
                if seen.insert(can) {
                    hits.push(can.to_string());
                }
                i += len;
            } else {
                out.push(chars[i]);
                i += 1;
            }
        }
        (out, hits)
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
            let probe_has_digit = probe.bytes().any(|b| b.is_ascii_digit());
            let spelling = AsciiProbe::new(probe);
            let sound = AsciiProbe::new(&psk);
            for (term, best) in self.phonetic_terms.iter().zip(&mut scores) {
                let len_max = probe.len().max(term.compact.len()) as f32;
                let len_diff = probe.len().abs_diff(term.compact.len());
                if *best >= 1.0 || (len_diff > 4 && len_diff as f32 / len_max > 0.45) {
                    continue;
                }
                // 纯英文探针（如 tablet）不召回带数字版本号的型号词（如 Fable 5 / DeepSeek V4）。
                let term_has_digit = term.compact.bytes().any(|b| b.is_ascii_digit());
                if term_has_digit && !probe_has_digit {
                    continue;
                }
                let sim = 1.0 - spelling.distance(&term.compact) as f32 / len_max;
                let sk_edit = sound.distance(&term.skeleton);
                let sk_max = psk.len().max(term.skeleton.len()).max(1) as f32;
                let sk_sim = 1.0 - sk_edit as f32 / sk_max;
                let same_head = probe.as_bytes().first() == term.compact.as_bytes().first();
                let same_sk_head = psk.as_bytes().first() == term.skeleton.as_bytes().first();
                let strong_spelling = sim >= 0.62 && (sk_edit <= 1 || (sk_sim >= 0.50 && same_sk_head));
                let strong_sound = term.skeleton.len() >= 3
                    && psk.len() >= 3
                    && psk.len().abs_diff(term.skeleton.len()) <= 1
                    && sk_edit <= 1
                    && (sim >= 0.45
                        || (term.skeleton.len() >= 4 && psk.len() >= 4 && same_head && sim >= 0.25));
                if strong_spelling || strong_sound {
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
}

pub fn preview(text: &str) -> Vec<PreviewPart> {
    let st = cell().read().unwrap();
    let chars: Vec<char> = text.chars().collect();
    let mut parts = Vec::new();
    let (mut i, mut start) = (0, 0);
    while i < chars.len() {
        if let Some((len, canonical)) = st.matcher.best_at(&chars, i) {
            if start < i {
                parts.push(PreviewPart { text: chars[start..i].iter().collect(), hit: None });
            }
            parts.push(PreviewPart { text: chars[i..i+len].iter().collect(), hit: Some(canonical.to_owned()) });
            i += len;
            start = i;
        } else {
            i += 1;
        }
    }
    if start < i {
        parts.push(PreviewPart { text: chars[start..].iter().collect(), hit: None });
    }
    parts
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ConfusionPair {
    pub wrong: String,
    pub right: String,
    #[serde(default)]
    pub count: u32,
}

#[derive(Default, Serialize, Deserialize)]
struct MistakeMemoryFile {
    #[serde(default)]
    confusions: Vec<ConfusionPair>,
}

#[derive(Default)]
struct State {
    decisions: Option<Decisions>,
    load_error: Option<String>,
    base: Vec<AliasEntry>,
    learned: LearnedStore,
    mistake_memory: Vec<ConfusionPair>,
    matcher: Matcher,
}

impl State {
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
        self.matcher = Matcher::build(&all);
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
        // 本地动态错音记忆库（可选文件，缺省为空，不阻塞词典加载）
        let memory = read_json::<MistakeMemoryFile>("mistake-memory.json").ok().flatten().unwrap_or_default();
        st.mistake_memory = memory.confusions;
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

pub fn get_decisions() -> Result<Option<Decisions>, String> {
    let st = cell().read().unwrap();
    st.ensure_loaded()?;
    Ok(st.decisions.clone())
}

pub fn set_dictionary(entries: Vec<AliasEntry>, decisions: Decisions) -> Result<(), String> {
    let mut st = cell().write().unwrap();
    st.ensure_loaded()?;
    let file = DictionaryFile { entries, decisions };
    replace_json("dictionary-v2.json", &file)?;
    st.decisions = Some(file.decisions);
    // 忽略一个原本就未启用的待分拣词时，只保存决定，不重建索引。
    if st.base != file.entries {
        st.base = file.entries;
        st.rebuild();
    }
    Ok(())
}

pub fn apply(text: &str) -> (String, Vec<String>) {
    cell().read().unwrap().matcher.apply(text)
}

/// 中文语境高频易错词候选召回（零显存外挂）：补齐拉丁音近召回对中文同音误听（认测/转落/夜角/聚中/像素度/互联回退）的盲区。
const CONTEXT_GROUPS: &[(&[&str], &[&str])] = &[
    (
        &[
            "录音", "听写", "转写", "转录", "转落", "专入", "转入", "双录", "认测", "润色",
            "山谷", "山格", "闪谷", "三口", "typescript", "tablet", "tabular", "tablist",
            "type list", "typelist", "template",
        ],
        &["Typeless", "山谷Valley", "深度润色", "自然整理", "转录"],
    ),
    (&["回退", "退回", "护栏", "互联回退", "相似", "像素度", "覆盖", "延迟", "分段"], &["护栏", "相似度", "覆盖率"]),
    (&["千万三点五", "千问", "qwen"], &["Qwen3.5-4B"]),
    (&["慢读", "曼读", "readmaster"], &["慢读", "ReadMaster"]),
    (&["页脚", "夜角", "页眉", "居中", "聚中", "字号", "排版", "标题", "表格"], &["页脚", "居中", "排版"]),
    (&["轻声", "精神", "增益", "正义", "底噪", "缔造", "分贝", "db", "麦克风"], &["轻声", "增益", "底噪"]),
];

fn context_terms_for(text: &str) -> Vec<String> {
    let low = text.to_lowercase();
    let mut out = Vec::new();
    for (triggers, terms) in CONTEXT_GROUPS {
        if triggers.iter().any(|t| low.contains(t)) {
            for &term in *terms {
                if !out.iter().any(|x: &String| x.eq_ignore_ascii_case(term)) {
                    out.push(term.to_string());
                }
            }
        }
    }
    out
}

/// 检查文本是否命中错词（纯 ASCII 词要求词边界，避免 zap 误中 pizza；中文/混合词直接子串匹配）。
fn contains_trigger(text_low: &str, needle_low: &str) -> bool {
    if needle_low.is_empty() {
        return false;
    }
    let ascii_word = needle_low.bytes().all(|b| b.is_ascii_alphanumeric() || b == b' ' || b == b'-');
    if !ascii_word {
        return text_low.contains(needle_low);
    }
    let bytes = text_low.as_bytes();
    let nb = needle_low.as_bytes();
    let mut start = 0;
    while let Some(pos) = text_low[start..].find(needle_low) {
        let abs = start + pos;
        let end = abs + nb.len();
        let left_ok = abs == 0 || !bytes[abs - 1].is_ascii_alphanumeric();
        let right_ok = end == bytes.len() || !bytes[end].is_ascii_alphanumeric();
        if left_ok && right_ok {
            return true;
        }
        start = abs + 1;
    }
    false
}

/// 本地动态错音记忆检索（零显存 RAG）：
/// 1. 最高优先级：实时学词队列 `learned.suggestions`（昨天在输入框手动改过一次，今天立刻动态提醒模型）
/// 2. 次优先级：离线从本人历史录音挖掘的 `mistake-memory.json`（语境敏感同音混淆对）
fn mistake_hints_for(
    text: &str,
    suggestions: &[Suggestion],
    memory: &[ConfusionPair],
    max_hints: usize,
) -> Vec<String> {
    if text.is_empty() || max_hints == 0 {
        return Vec::new();
    }
    let low = text.to_lowercase();
    let mut out = Vec::with_capacity(max_hints);
    let mut seen_wrong: HashSet<String> = HashSet::new();
    let mut push_pair = |wrong: &str, right: &str| {
        if out.len() >= max_hints {
            return;
        }
        let w = wrong.trim();
        let r = right.trim();
        if w.chars().count() < 2 || r.is_empty() || w.eq_ignore_ascii_case(r) {
            return;
        }
        let wl = w.to_lowercase();
        let rl = r.to_lowercase();
        if seen_wrong.contains(&wl) {
            return;
        }
        if contains_trigger(&low, &wl) && !contains_trigger(&low, &rl) {
            seen_wrong.insert(wl);
            out.push(format!("{w}→{r}"));
        }
    };
    for s in suggestions {
        push_pair(&s.wrong, &s.right);
    }
    for m in memory {
        push_pair(&m.wrong, &m.right);
    }
    out
}

pub fn candidates_for(text: &str, max_terms: usize) -> Vec<String> {
    if text.is_empty() || max_terms == 0 {
        return Vec::new();
    }
    let st = cell().read().unwrap();
    let rag = mistake_hints_for(text, &st.learned.suggestions, &st.mistake_memory, 4);
    let ctx = context_terms_for(text);
    // 为命中的动态错音 RAG 提示和中文语境高频词预留名额，避免被低分拉丁近音候选挤出截断线。
    let reserved = (rag.len() + ctx.len()).min(max_terms.min(8));
    let latin_budget = max_terms.saturating_sub(reserved);
    let mut out: Vec<String> = Vec::with_capacity(max_terms);
    for hint in rag {
        if out.len() >= max_terms {
            break;
        }
        if !out.iter().any(|x| x.eq_ignore_ascii_case(&hint)) {
            out.push(hint);
        }
    }
    let latin_all = st.matcher.candidates_for(text, max_terms);
    for term in latin_all.iter().take(latin_budget) {
        if out.len() >= max_terms {
            break;
        }
        if !out.iter().any(|x| x.eq_ignore_ascii_case(term)) {
            out.push(term.clone());
        }
    }
    for term in ctx {
        if out.len() >= max_terms {
            break;
        }
        if !out.iter().any(|x| x.eq_ignore_ascii_case(&term)) {
            out.push(term);
        }
    }
    if out.len() < max_terms {
        for term in latin_all {
            if out.len() >= max_terms {
                break;
            }
            if !out.iter().any(|x| x.eq_ignore_ascii_case(&term)) {
                out.push(term);
            }
        }
    }
    out
}

pub fn is_canonical(word: &str) -> bool {
    cell().read().unwrap().matcher.is_canonical(word)
}

/// 词典里（含学到的词）在这段文字里出现过的词，给 Typeless 老师判「近音但落在词上」用。
pub fn terms_in(text: &str) -> Vec<String> {
    let alnum = |s: &str| -> String { s.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect() };
    let hay = alnum(text);
    let st = cell().read().unwrap();
    st.matcher.canonicals.iter()
        .filter(|k| { let k = alnum(k); k.chars().count() >= 2 && hay.contains(&k) })
        .cloned().collect()
}

pub fn get_learned() -> LearnedStore {
    cell().read().unwrap().learned.clone()
}

pub fn record_correction(wrong: &str, right: &str, app: &str, auto: bool) -> Result<(bool, Option<String>), String> {
    let mut st = cell().write().unwrap();
    let mut next = st.learned.clone();
    let eligible = auto && !st.matcher.is_canonical(wrong);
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
    if wk.is_empty() || rk.is_empty() || wrong == right {
        return (false, None);
    }
    if next.learned.iter().any(|l| l.canonical == right &&
        (norm_key(&l.canonical) == wk || l.aliases.iter().any(|a| norm_key(a) == wk))) {
        return (false, None);
    }
    let ts = now_iso();
    let pos = next.suggestions.iter().position(|s| norm_key(&s.wrong) == wk && norm_key(&s.right) == rk);
    let count = pos.map(|i| next.suggestions.remove(i).count.saturating_add(1)).unwrap_or(1);
    // 用户 2026-12-15 定：多字词第一次改就生效（带撤销提示）。单字、虚词等 learn.rs 判为不自动的，仍只进建议。
    if auto {
        promote_into_learned(&mut next.learned, right, wrong, &ts);
        return (true, Some(right.to_owned()));
    }
    next.suggestions.insert(0, Suggestion {
        wrong: wrong.to_owned(), right: right.to_owned(), count, last: ts, app: app.to_owned(),
    });
    next.suggestions.truncate(200);
    (true, None)
}

fn promote_into_learned(list: &mut Vec<LearnedEntry>, canonical: &str, alias: &str, added: &str) {
    let ck = norm_key(canonical);
    let ak = norm_key(alias);
    if let Some(existing) = list.iter_mut().find(|l| norm_key(&l.canonical) == ck) {
        if !ak.is_empty() && !existing.aliases.iter().any(|a| norm_key(a) == ak) && ak != ck {
            existing.aliases.push(alias.to_string());
        }
        return;
    }
    let aliases = if ak.is_empty() || ak == ck { Vec::new() } else { vec![alias.to_string()] };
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
    let wrong = wrong.trim();
    let right = right.trim();
    if right.is_empty() || right.chars().count() > 80 || wrong.chars().count() > 80
        || right.contains(['\n', '\r']) || wrong.contains(['\n', '\r']) {
        return Err("请填写 1–80 字的标准写法，限一行".into());
    }
    let wk = norm_key(wrong);
    let rk = norm_key(right);
    let mut st = cell().write().unwrap();
    let mut next = st.learned.clone();
    next.suggestions.retain(|s| norm_key(&s.wrong) != wk || norm_key(&s.right) != rk);
    if !wk.is_empty() && wk != rk {
        for word in &mut next.learned {
            word.aliases.retain(|alias| norm_key(alias) != wk);
        }
    }
    promote_into_learned(&mut next.learned, right, wrong, &now_iso());
    st.commit_learned(next)?;
    Ok(st.learned.clone())
}

pub fn dismiss_suggestion(wrong: &str, right: &str) -> Result<LearnedStore, String> {
    let mut st = cell().write().unwrap();
    let mut next = st.learned.clone();
    let (wk, rk) = (norm_key(wrong), norm_key(right));
    next.suggestions.retain(|s| norm_key(&s.wrong) != wk || norm_key(&s.right) != rk);
    st.commit_learned(next)?;
    Ok(st.learned.clone())
}

/// 撤销刚学会的一条：从「正词」的别名里去掉「错词」，正词没有别名了就整条删掉。
pub fn undo_correction(wrong: &str, right: &str) -> Result<LearnedStore, String> {
    let mut st = cell().write().unwrap();
    let mut next = st.learned.clone();
    let (wk, rk) = (norm_key(wrong), norm_key(right));
    for entry in next.learned.iter_mut().filter(|l| norm_key(&l.canonical) == rk) {
        entry.aliases.retain(|a| norm_key(a) != wk);
    }
    next.learned.retain(|l| norm_key(&l.canonical) != rk || !l.aliases.is_empty());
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
        state.base.push(AliasEntry { canonical: "VioRelay".into(), aliases: vec!["BioRelay".into()] });
        state.rebuild();
        assert_eq!(state.matcher.apply("那个file relay的听写模式").0, "那个VioRelay的听写模式");
        assert_eq!(state.matcher.apply("Fire Relay 听写").0, "VioRelay 听写");
        assert_eq!(state.base[0].aliases, ["BioRelay"]);
        assert_eq!(state.matcher.apply("type this, Tablet, 精神和正义").0, "type this, Tablet, 精神和正义");
        assert!(state.matcher.candidates_for("我用 type this", 12).contains(&"Typeless".to_owned()));
        // 真实翻车回归：tablet 必须召回 Typeless，绝不能误召回 Fable 5 或 Fable
        state.base.push(AliasEntry { canonical: "Fable 5".into(), aliases: vec![] });
        state.base.push(AliasEntry { canonical: "Fable".into(), aliases: vec![] });
        state.rebuild();
        let cand = state.matcher.candidates_for("它转录的真的是跟tablet差不多了吗", 12);
        assert!(cand.contains(&"Typeless".to_owned()), "cand={cand:?}");
        assert!(!cand.contains(&"Fable 5".to_owned()), "cand={cand:?}");
        assert!(!cand.contains(&"Fable".to_owned()), "cand={cand:?}");
        assert_eq!(state.matcher.apply("type list 和 tablist 都改对").0, "Typeless 和 Typeless 都改对");
    }

    #[test]
    fn alias_matches_selfcheck_cases() {
        let entries = vec![
            AliasEntry { canonical: "GrokBuild".into(), aliases: vec!["grok build".into()] },
            AliasEntry { canonical: "SuperGrok".into(), aliases: vec![] },
            AliasEntry { canonical: "vibecoding".into(), aliases: vec!["vibe coding".into()] },
            AliasEntry { canonical: "B站".into(), aliases: vec!["b站".into()] },
            AliasEntry { canonical: "Tibo".into(), aliases: vec!["tibo".into()] },
            AliasEntry { canonical: "DeepSeek-V4-Flash".into(), aliases: vec![] },
            AliasEntry { canonical: "pi".into(), aliases: vec![] },
            AliasEntry { canonical: "Typeless".into(), aliases: vec![] },
            AliasEntry { canonical: "微信 Clawbot".into(), aliases: vec![] },
            AliasEntry { canonical: "VioRelay_trans".into(), aliases: vec![] },
            AliasEntry { canonical: "Claude Code".into(), aliases: vec!["cloud code".into()] },
        ];
        let m = Matcher::build(&entries);
        let cases = [
            (
                "用 grok build 跑一下，再看 supergrok 和 vibe coding",
                "用 GrokBuild 跑一下，再看 SuperGrok 和 vibecoding",
            ),
            (
                "打开 b站 看 tibo 的视频，顺便问 deepseek-v4 flash",
                "打开 B站 看 Tibo 的视频，顺便问 DeepSeek-V4-Flash",
            ),
            (
                "API 和 pipeline 不该命中 pi，typeless 应该改成 Typeless",
                "API 和 pipeline 不该命中 pi，Typeless 应该改成 Typeless",
            ),
            (
                "微信Clawbot 和 viorelay_trans 都要命中",
                "微信 Clawbot 和 VioRelay_trans 都要命中",
            ),
            (
                "claude code 要整体命中，claudecodex 不该命中",
                "Claude Code 要整体命中，claudecodex 不该命中",
            ),
            ("用 cloud code 写代码", "用 Claude Code 写代码"),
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
            AliasEntry { canonical: "ZeppBridge".into(), aliases: vec![] },
            AliasEntry { canonical: "VioRelay".into(), aliases: vec![] },
            AliasEntry { canonical: "Liquid Glass".into(), aliases: vec![] },
            AliasEntry { canonical: "Antigravity".into(), aliases: vec![] },
        ];
        let m = Matcher::build(&entries);
        let cands = m.candidates_for("打开 zapridge 对比 typress 和 viorealy 的 liquid class 效果", 10);
        assert!(cands.contains(&"ZeppBridge".to_string()), "cands={cands:?}");
        assert!(cands.contains(&"Typeless".to_string()), "cands={cands:?}");
        assert!(cands.contains(&"VioRelay".to_string()), "cands={cands:?}");
        assert!(cands.contains(&"Liquid Glass".to_string()), "cands={cands:?}");
        assert!(!cands.contains(&"Antigravity".to_string()), "unrelated term should not be recalled");
    }

    #[test]
    fn context_terms_recall_guard_and_model_terms() {
        let ctx = super::context_terms_for("看看山谷软件更新后的互联回退和润色，本地模型千万三点五，曼读独立于Readmaster");
        for want in ["山谷Valley", "深度润色", "护栏", "Qwen3.5-4B", "慢读", "ReadMaster"] {
            assert!(ctx.iter().any(|x| x == want), "missing {want} in {ctx:?}");
        }
    }

    #[test]
    fn mistake_memory_and_live_suggestions_recall_dynamic_hints() {
        let live = vec![Suggestion {
            wrong: "白板".into(),
            right: "排版".into(),
            count: 1,
            last: String::new(),
            app: "test".into(),
        }];
        let mem = vec![
            super::ConfusionPair { wrong: "绘画".into(), right: "会话".into(), count: 12 },
            super::ConfusionPair { wrong: "zap".into(), right: "Zepp".into(), count: 17 },
        ];
        // 昨天手动改过一次的白板→排版，以及离线记忆的绘画→会话都立刻命中；pizza 不该误触发 zap
        let hints = super::mistake_hints_for("这个绘画里的白板样式像 pizza 一样乱", &live, &mem, 4);
        assert_eq!(hints, vec!["白板→排版", "绘画→会话"]);
        // 若原文已经出现正确词，则不重复提示
        let no_dup = super::mistake_hints_for("这个会话里讨论绘画", &live, &mem, 4);
        assert!(no_dup.is_empty(), "no_dup={no_dup:?}");
        // 纯英文词边界精确命中
        let en = super::mistake_hints_for("打开 zap 应用", &live, &mem, 4);
        assert_eq!(en, vec!["zap→Zepp"]);
    }

    #[test]
    fn first_correction_is_learned_and_survives_serialization() {
        let mut store = LearnedStore::default();
        assert_eq!(note_correction(&mut store, "tabless", "Typeless", "test", true).1.as_deref(), Some("Typeless"));
        let restored: LearnedStore = serde_json::from_slice(&serde_json::to_vec(&store).unwrap()).unwrap();
        // 同一条再改一次不重复入库。
        let mut again = restored.clone();
        assert_eq!(note_correction(&mut again, "TABLess", "Typeless", "test", true), (false, None));
        let mut state = State { learned: restored, ..Default::default() };
        state.rebuild();
        assert_eq!(state.matcher.apply("试一下 tabless").0, "试一下 Typeless");
        // 不自动的（单字、虚词）改多少次都只进建议。
        let mut store = LearnedStore::default();
        for _ in 0..3 { note_correction(&mut store, "扁肉", "扁食", "test", false); }
        assert!(store.learned.is_empty());
        assert_eq!(store.suggestions[0].count, 3);
    }
}
