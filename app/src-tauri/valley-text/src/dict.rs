//! 个人词典的匹配与召回（纯计算，不读写文件、不放全局状态）：
//! - 别名匹配器：按首字符建哈希索引（O(N) 而非 O(N×M)），拉丁整词不分大小写、空格/连字符/下划线可有可无、中文按子串、同位置取最长。
//! - 读音/音近候选检索（candidates_for）：为没有词表提示的 Cohere 识别原文召回词典中读音/拼写相近的术语，作为 `<terms>` 交给云端整理结合上下文纠正。
//! - `Dict`：词典 + 学到的词 + `Vocab`（内置别名和语境词组，数据目录 vocab.json）合成的一份，`valley` 和评测都用它。

use std::collections::{HashMap, HashSet};
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::phonetic::{ascii_compact, fold_char, levenshtein_ascii, norm_key, phonetic_skeleton};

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

/// 学到的词。`id`、`updated`（毫秒）、`deleted`、`owner`、`device` 是同步用的；
/// 删掉的词留空白标记（别名清空、`deleted`），匹配和界面都不看它，同一个词再学到就复活。
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
pub struct LearnedEntry {
    #[serde(default)]
    pub id: String,
    pub canonical: String,
    #[serde(default)]
    pub aliases: Vec<String>,
    #[serde(default)]
    pub added: String,
    #[serde(default)]
    pub updated: i64,
    #[serde(default)]
    pub deleted: bool,
    #[serde(default)]
    pub owner: String,
    #[serde(default)]
    pub device: String,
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

/// 常见高频普通英文词（严格字典序，供 binary_search）：
/// 1) 音近召回 `candidates_for` 跳过这些单探针（双词组合如 `cloudcode`/`liquidclass` 仍保留），
///    避免 `Cloud Drive` 召回 `Claude`、`Eagle Light` 召回 `Alight`、英文口语拖出大量无关词典项；
/// 2) 学词 `learn.rs` 复用它，避免把常见英文词（如 `head`、`ultra`）一次就自动学成全局硬替换。
/// 注意：刻意不收录常见专名误听词（如 `tablet`/`template`/`typescript`/`class`/`grass`/`aligned`/`file`/`fire`/`hour`/`market`/`cookie`/`zebra`）。
const COMMON_EN_WORDS: &[&str] = &[
    "about", "above", "across", "actually", "after", "again", "against", "agree",
    "allow", "almost", "along", "already", "also", "always", "among", "another",
    "anything", "around", "audio", "available", "back", "base", "basically", "because",
    "become", "been", "before", "behind", "being", "below", "best", "better",
    "between", "beyond", "both", "branch", "bring", "build", "button", "cache",
    "call", "campus", "cannot", "cant", "change", "chat", "check", "clean",
    "clear", "click", "client", "close", "cloud", "colleague", "colleagues", "color",
    "come", "commit", "common", "communicate", "communication", "complete", "config", "consider",
    "considered", "constraint", "constraints", "content", "continue", "copy", "core", "could",
    "count", "create", "currently", "custom", "data", "debug", "default", "delete",
    "describe", "design", "designing", "detail", "developer", "development", "different", "direct",
    "directly", "discover", "discuss", "does", "done", "dont", "down", "download",
    "drive", "during", "each", "early", "easily", "easy", "edit", "either",
    "empty", "enough", "ensure", "error", "especially", "even", "every", "everyone",
    "exactly", "example", "expect", "expectation", "expectations", "export", "fake", "fast",
    "feature", "feel", "filter", "final", "finally", "find", "fine", "first",
    "folder", "follow", "format", "forward", "four", "fourth", "free", "from",
    "full", "function", "generally", "give", "going", "good", "great", "group",
    "grow", "hard", "hasn", "have", "having", "head", "help", "here",
    "high", "highlight", "history", "hook", "however", "image", "implication", "implications",
    "import", "important", "improve", "include", "increase", "index", "info", "input",
    "inside", "install", "instead", "into", "invite", "issue", "issues", "junior",
    "just", "keep", "kill", "kind", "know", "large", "last", "late",
    "later", "lead", "learn", "leave", "level", "light", "like", "limit",
    "line", "link", "live", "local", "long", "look", "lose", "love",
    "main", "make", "manage", "manual", "many", "match", "maybe", "mean",
    "means", "meet", "meeting", "meetings", "memory", "merge", "message", "method",
    "might", "minute", "misunderstanding", "mode", "model", "month", "more", "moreover",
    "most", "move", "much", "music", "must", "name", "native", "need",
    "neither", "network", "never", "next", "nice", "none", "normal", "normally",
    "note", "nothing", "notice", "noticed", "number", "object", "offer", "often",
    "okay", "only", "open", "opinion", "opinions", "option", "options", "order",
    "organize", "other", "otherwise", "output", "outside", "over", "package", "page",
    "paper", "parse", "part", "path", "people", "photo", "ping", "place",
    "plan", "please", "plus", "point", "possible", "pretty", "print", "private",
    "probably", "problem", "process", "progress", "project", "prompt", "provide", "public",
    "pull", "push", "quality", "query", "question", "questions", "quickly", "quite",
    "range", "rather", "reach", "read", "real", "really", "reasonable", "recently",
    "record", "refresh", "release", "reload", "remain", "remember", "remote", "remove",
    "report", "request", "reset", "response", "result", "review", "right", "risk",
    "risks", "route", "rule", "rules", "said", "same", "save", "score",
    "screen", "script", "search", "second", "section", "send", "serve", "server",
    "session", "setting", "shall", "short", "should", "show", "side", "sides",
    "simple", "simply", "since", "single", "site", "size", "slow", "slowly",
    "small", "solve", "some", "someone", "something", "sometimes", "sorry", "source",
    "speak", "specific", "spend", "stand", "star", "start", "state", "status",
    "stay", "step", "still", "stop", "store", "string", "study", "style",
    "such", "summary", "support", "sure", "sync", "system", "table", "take",
    "talk", "target", "task", "tasks", "team", "teammate", "teammates", "tell",
    "test", "text", "than", "thank", "thanks", "that", "thats", "their",
    "them", "then", "there", "therefore", "these", "they", "thing", "things",
    "think", "third", "this", "those", "though", "thread", "three", "through",
    "time", "title", "today", "together", "token", "tool", "tools", "total",
    "totally", "toward", "towards", "trace", "true", "turn", "ultra", "under",
    "understand", "unreasonable", "until", "update", "upload", "used", "user", "using",
    "usually", "value", "version", "very", "video", "view", "voice", "wait",
    "walk", "want", "watch", "weather", "week", "well", "were", "what",
    "when", "where", "whether", "which", "while", "will", "window", "with",
    "within", "without", "wont", "word", "words", "work", "workload", "world",
    "would", "write", "wrong", "yeah", "year", "years", "your", "youre",
];

/// 判断纯英文词是否为常见普通词（不分大小写；用于跳过音近误召回与防学词误杀）。
pub fn is_common_english_word(word: &str) -> bool {
    let trimmed = word.trim();
    if trimmed.len() < 3 || !trimmed.bytes().all(|b| b.is_ascii_alphabetic()) {
        return false;
    }
    let lower = trimmed.to_ascii_lowercase();
    COMMON_EN_WORDS.binary_search(&lower.as_str()).is_ok()
}

fn extract_latin_probes(text: &str) -> Vec<(String, bool)> {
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
            probes.push((words[i].clone(), false));
        }
        if i + 1 < words.len() {
            let pair = format!("{}{}", words[i], words[i + 1]);
            if pair.len() >= 4 && pair.len() <= 24 && seen.insert(pair.clone()) {
                probes.push((pair, true));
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
        for (probe, is_pair) in &probes {
            // 1) 单个常见普通英文词不做音近召回（防 `Cloud Drive` 拖出 `Claude`、`Eagle Light` 拖出 `Alight`）；
            //    双词组合探针（如 `cloudcode`、`liquidclass`）照常参与。
            if !*is_pair && is_common_english_word(probe) {
                continue;
            }
            // 2) 原文已经精确命中词典里的标准写法（如 `OpenCode`、`DeepSeek`），
            //    不再拿它去做模糊匹配拖出无关亲戚词（`OpenBot`、`OpenClaw`、`DeepSWE`）。
            if self.canonicals.contains(probe.as_str()) {
                continue;
            }
            let psk = phonetic_skeleton(probe);
            let probe_has_digit = probe.bytes().any(|b| b.is_ascii_digit());
            let spelling = AsciiProbe::new(probe);
            let sound = AsciiProbe::new(&psk);
            for (term, best) in self.phonetic_terms.iter().zip(&mut scores) {
                let len_max = probe.len().max(term.compact.len()) as f32;
                let len_diff = probe.len().abs_diff(term.compact.len());
                if *best >= 1.0 || len_diff > 4 || len_diff as f32 / len_max > 0.35 {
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
                // 短词（<=5 字母）跨首读音骨架不允许模糊召回，防止 `light→Alight`、`work→Hark` 这类硬凑。
                if (probe.len() <= 5 || term.compact.len() <= 5) && !same_sk_head {
                    continue;
                }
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

#[derive(Serialize)]
pub struct PreviewPart {
    pub text: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hit: Option<String>,
}

/// 中文语境高频易错词：原文里出现任一触发词，就把这组词放进 `<terms>`，补拉丁音近召回对中文同音误听（认测/转落/夜角/聚中/像素度/互联回退）的盲区。
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
pub struct ContextGroup {
    pub triggers: Vec<String>,
    pub terms: Vec<String>,
}

/// 内置别名（常被写歪的写法）和语境词组。生效的是数据目录的 `vocab.json`，程序自带的默认值是 `app/src/data/seed-aliases.json`。
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
#[serde(default)]
pub struct Vocab {
    #[serde(rename = "_说明", skip_serializing_if = "String::is_empty")]
    pub note: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hotwords: Vec<String>,
    pub entries: Vec<AliasEntry>,
    pub context: Vec<ContextGroup>,
}

impl Vocab {
    pub fn builtin() -> Self {
        serde_json::from_str(include_str!("../../../src/data/seed-aliases.json")).expect("内置别名格式错误")
    }
}

fn context_terms_for(text: &str, groups: &[ContextGroup]) -> Vec<String> {
    let low = text.to_lowercase();
    let mut out = Vec::new();
    for group in groups {
        if group.triggers.iter().any(|t| !t.is_empty() && low.contains(&t.to_lowercase())) {
            for term in &group.terms {
                if !out.iter().any(|x: &String| x.eq_ignore_ascii_case(term)) {
                    out.push(term.clone());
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

/// 动态错音提示：学词待确认队列 `learned.suggestions` 里在原文命中的「错→对」
/// （昨天在输入框手动改过一次，今天整理时就提醒模型）。
fn mistake_hints_for(text: &str, suggestions: &[Suggestion], max_hints: usize) -> Vec<String> {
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
    out
}

/// 一份可直接用的词典：分拣后的词条、学到的词和内置别名合在一起，外加学词待确认建议（给 `<terms>`）和识别热词（给 `RunParams.prompt`）。
#[derive(Default)]
pub struct Dict {
    matcher: Matcher,
    suggestions: Vec<Suggestion>,
    context: Vec<ContextGroup>,
    hotwords: Vec<String>,
}

fn looks_like_url_or_domain(term: &str) -> bool {
    let low = term.to_ascii_lowercase();
    if low.starts_with("http://") || low.starts_with("https://") {
        return true;
    }
    [".com", ".cn", ".org", ".net", ".io", ".page", ".dev", ".app"]
        .iter()
        .any(|suf| low.ends_with(suf))
}

fn build_hotwords(vocab: &Vocab) -> Vec<String> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for raw in &vocab.hotwords {
        let term = raw.trim();
        let chars = term.chars().count();
        if chars < 2 || chars > 32 || term.chars().any(|c| c.is_control()) || looks_like_url_or_domain(term) {
            continue;
        }
        let key = norm_key(term);
        if key.is_empty() || !seen.insert(key) {
            continue;
        }
        out.push(term.to_string());
    }
    out
}

impl Dict {
    /// 合并顺序：学到的词 → 分拣后的词条 → 内置别名（只补还没有的写法，保留学词和用户指定写法的优先级）。
    pub fn build(base: &[AliasEntry], learned: &LearnedStore, vocab: &Vocab) -> Self {
        let mut all = learned.learned.iter().filter(|l| !l.deleted).map(|l| AliasEntry {
            canonical: l.canonical.clone(), aliases: l.aliases.clone(),
        }).collect::<Vec<_>>();
        all.extend(base.iter().cloned());
        for mut entry in vocab.entries.iter().cloned() {
            entry.aliases.retain(|alias| !all.iter().any(|e| e.aliases.contains(alias)));
            if !entry.aliases.is_empty() || !all.iter().any(|e| e.canonical == entry.canonical) {
                all.push(entry);
            }
        }
        let hotwords = build_hotwords(vocab);
        Self { matcher: Matcher::build(&all), suggestions: learned.suggestions.clone(), context: vocab.context.clone(), hotwords }
    }

    /// 从数据目录读 `dictionary-v2.json`、`learned.json` 和 `vocab.json`；前两个不存在当空，`vocab.json` 不存在用程序自带的默认值。
    pub fn load(dir: &Path) -> Result<Self, String> {
        #[derive(Deserialize)]
        struct DictionaryFile { entries: Vec<AliasEntry> }
        let read = |name: &str| -> Result<Option<Vec<u8>>, String> {
            match std::fs::read(dir.join(name)) {
                Ok(data) => Ok(Some(data)),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
                Err(e) => Err(format!("{name} 读取失败：{e}")),
            }
        };
        let parse = |name: &str, data: &[u8]| format!("{name} 格式异常：{}", serde_json::from_slice::<serde_json::Value>(data).err().map(|e| e.to_string()).unwrap_or_default());
        let base = if let Some(data) = read("dictionary-v2.json")? {
            serde_json::from_slice::<DictionaryFile>(&data).map_err(|_| parse("dictionary-v2.json", &data))?.entries
        } else {
            Vec::new()
        };
        let learned = match read("learned.json")? {
            Some(data) => serde_json::from_slice(&data).map_err(|_| parse("learned.json", &data))?,
            None => LearnedStore::default(),
        };
        let vocab = match read("vocab.json")? {
            Some(data) => serde_json::from_slice(&data).map_err(|_| parse("vocab.json", &data))?,
            None => Vocab::builtin(),
        };
        Ok(Self::build(&base, &learned, &vocab))
    }

    /// 只换学词待确认建议，不重建匹配器。
    pub fn set_suggestions(&mut self, suggestions: Vec<Suggestion>) {
        self.suggestions = suggestions;
    }

    pub fn matcher(&self) -> &Matcher {
        &self.matcher
    }

    /// 返回（替换后的文本，命中的标准写法去重列表）。
    pub fn apply(&self, text: &str) -> (String, Vec<String>) {
        self.matcher.apply(text)
    }

    /// 整理时放进 `<terms>` 的候选：学词待确认建议里命中的「错→对」、拉丁近音词、中文语境高频词。
    pub fn candidates_for(&self, text: &str, max_terms: usize) -> Vec<String> {
        if text.is_empty() || max_terms == 0 {
            return Vec::new();
        }
        let rag = mistake_hints_for(text, &self.suggestions, 4);
        let ctx = context_terms_for(text, &self.context);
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
        let latin_all = self.matcher.candidates_for(text, max_terms);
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

    /// 传给本地 ASR 引擎（如 Qwen3-ASR）`RunParams.prompt` 的紧凑热词表，严格限制词数和字节数避免拖慢预填充或引入幻觉。
    pub fn asr_prompt(&self, max_terms: usize, max_bytes: usize) -> String {
        if max_terms == 0 || max_bytes == 0 {
            return String::new();
        }
        let mut out = String::new();
        let mut count = 0usize;
        for term in &self.hotwords {
            if count >= max_terms {
                break;
            }
            let sep_len = if out.is_empty() { 0 } else { 2 };
            if out.len() + sep_len + term.len() > max_bytes {
                continue;
            }
            if !out.is_empty() {
                out.push_str(", ");
            }
            out.push_str(term);
            count += 1;
        }
        out
    }

    pub fn is_canonical(&self, word: &str) -> bool {
        self.matcher.is_canonical(word)
    }

    /// 词典里（含学到的词）在这段文字里出现过的词。
    pub fn terms_in(&self, text: &str) -> Vec<String> {
        let alnum = |s: &str| -> String { s.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect() };
        let hay = alnum(text);
        self.matcher.canonicals.iter()
            .filter(|k| { let k = alnum(k); k.chars().count() >= 2 && hay.contains(&k) })
            .cloned().collect()
}

    /// 设置页「试一句」：按词典切出命中的片段。
    pub fn preview(&self, text: &str) -> Vec<PreviewPart> {
        let chars: Vec<char> = text.chars().collect();
        let mut parts = Vec::new();
        let (mut i, mut start) = (0, 0);
        while i < chars.len() {
            if let Some((len, canonical)) = self.matcher.best_at(&chars, i) {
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
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn common_en_list_is_sorted_and_blocks_false_recalls() {
        assert!(COMMON_EN_WORDS.windows(2).all(|w| w[0] < w[1]), "COMMON_EN_WORDS must stay strictly sorted");
        let entries = vec![
            AliasEntry { canonical: "Claude".into(), aliases: vec![] },
            AliasEntry { canonical: "Claude Code".into(), aliases: vec![] },
            AliasEntry { canonical: "Alight".into(), aliases: vec![] },
            AliasEntry { canonical: "OpenCode".into(), aliases: vec![] },
            AliasEntry { canonical: "OpenBot".into(), aliases: vec![] },
            AliasEntry { canonical: "OpenClaw".into(), aliases: vec![] },
            AliasEntry { canonical: "DeepSeek".into(), aliases: vec![] },
            AliasEntry { canonical: "DeepSWE".into(), aliases: vec![] },
            AliasEntry { canonical: "Hark".into(), aliases: vec![] },
            AliasEntry { canonical: "Lite".into(), aliases: vec![] },
            AliasEntry { canonical: "Manus".into(), aliases: vec![] },
            AliasEntry { canonical: "Canto".into(), aliases: vec![] },
            AliasEntry { canonical: "WorkBuddy".into(), aliases: vec![] },
            AliasEntry { canonical: "Liquid Glass".into(), aliases: vec![] },
        ];
        let m = Matcher::build(&entries);
        // 真实线上翻车 #1：Cloud Drive 不应召回 Claude
        assert!(!m.candidates_for("帮我卸载电脑上的 Cloud Drive", 10).contains(&"Claude".to_string()));
        // 真实线上翻车 #2：Eagle Light 不应召回 Alight
        assert!(!m.candidates_for("为我讲解一下 Eagle Light 是什么浏览器", 10).contains(&"Alight".to_string()));
        // 真实线上翻车 #3：已精确命中的 OpenCode / DeepSeek 不应拖出无关亲戚词
        let oc = m.candidates_for("打开 OpenCode 对比 DeepSeek", 10);
        for noise in ["OpenBot", "OpenClaw", "DeepSWE"] {
            assert!(!oc.contains(&noise.to_string()), "unexpected noise {noise} in {oc:?}");
        }
        // 真实线上翻车 #4：普通英文口语不应召回 Lite / Manus / Canto / Hark / WorkBuddy
        let en = m.candidates_for("Because people arrive late which means we cant work on this workload", 10);
        assert!(en.is_empty(), "expected no noise for plain English, got {en:?}");
        // 正例不能丢：双词组合 Cloud Code 仍召回 Claude Code；Aligned 仍召回 Alight；Liquid Class 仍召回 Liquid Glass
        assert!(m.candidates_for("用 cloud code 写代码", 10).contains(&"Claude Code".to_string()));
        assert!(m.candidates_for("这个 Aligned 应用不错", 10).contains(&"Alight".to_string()));
        assert!(m.candidates_for("看看 liquid class 效果", 10).contains(&"Liquid Glass".to_string()));
    }

    #[test]
    fn context_terms_recall_guard_and_model_terms() {
        let ctx = super::context_terms_for("看看山谷软件更新后的互联回退和润色，本地模型千万三点五，曼读独立于Readmaster", &Vocab::builtin().context);
        for want in ["山谷Valley", "深度润色", "护栏", "Qwen3.5-4B", "慢读", "ReadMaster"] {
            assert!(ctx.iter().any(|x| x == want), "missing {want} in {ctx:?}");
        }
    }

    #[test]
    fn live_suggestions_recall_dynamic_hints() {
        let live = ["白板→排版", "绘画→会话", "zap→Zepp"].map(|pair| {
            let (wrong, right) = pair.split_once('→').unwrap();
            Suggestion { wrong: wrong.into(), right: right.into(), count: 1, last: String::new(), app: "test".into() }
        });
        // 学词待确认里的错→对在原文出现就提示；pizza 不该误触发 zap
        let hints = super::mistake_hints_for("这个绘画里的白板样式像 pizza 一样乱", &live, 4);
        assert_eq!(hints, vec!["白板→排版", "绘画→会话"]);
        // 若原文已经出现正确词，则不重复提示
        let no_dup = super::mistake_hints_for("这个会话里讨论绘画", &live, 4);
        assert!(no_dup.is_empty(), "no_dup={no_dup:?}");
        // 纯英文词边界精确命中
        let en = super::mistake_hints_for("打开 zap 应用", &live, 4);
        assert_eq!(en, vec!["zap→Zepp"]);
    }

    #[test]
    fn vocab_file_replaces_builtin_without_rebuild() {
        let dir = std::env::temp_dir().join(format!("valley-vocab-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut vocab = Vocab::builtin();
        vocab.entries.push(AliasEntry { canonical: "山谷Valley".into(), aliases: vec!["山谷测试误听".into()] });
        vocab.context = vec![ContextGroup { triggers: vec!["测试触发".into()], terms: vec!["测试词".into()] }];
        std::fs::write(dir.join("vocab.json"), serde_json::to_vec(&vocab).unwrap()).unwrap();
        let dict = Dict::load(&dir);
        std::fs::remove_dir_all(&dir).ok();
        let dict = dict.unwrap();
        assert_eq!(dict.apply("打开山谷测试误听").0, "打开山谷Valley");
        assert!(dict.candidates_for("测试触发一下", 8).contains(&"测试词".to_owned()));
        // 语境词组整份换成文件里的，自带的那几组不再生效
        assert!(!dict.candidates_for("山谷录音", 8).contains(&"Typeless".to_owned()));
        // 目录里没有 vocab.json 就用自带的默认值
        let empty = std::env::temp_dir().join(format!("valley-vocab-empty-{}", std::process::id()));
        std::fs::create_dir_all(&empty).unwrap();
        let fallback = Dict::load(&empty);
        std::fs::remove_dir_all(&empty).ok();
        assert!(fallback.unwrap().candidates_for("山谷录音", 8).contains(&"Typeless".to_owned()));
    }

    #[test]
    fn asr_prompt_uses_only_explicit_vocab_hotwords_within_budget() {
        let base = vec![
            AliasEntry { canonical: "豆包输入法".into(), aliases: vec![] },
        ];
        let learned = LearnedStore {
            suggestions: vec![],
            learned: vec![
                LearnedEntry { canonical: "ZeppBridge".into(), deleted: false, ..Default::default() },
            ],
        };
        // 默认不显式配置 hotwords 时返回空串，避免全局静态热词把无关词强拉偏移（如 Gadget Bridge→ZeppBridge）
        let empty_vocab = Vocab {
            entries: vec![AliasEntry { canonical: "DeepSeek".into(), aliases: vec![] }],
            ..Default::default()
        };
        assert_eq!(Dict::build(&base, &learned, &empty_vocab).asr_prompt(20, 200), "");

        let vocab = Vocab {
            hotwords: vec![
                "Typeless".into(),
                "MSIX".into(),
                ".env".into(),
                "typeless".into(),
                "zeppbridge.com".into(),
            ],
            ..Default::default()
        };
        let dict = Dict::build(&base, &learned, &vocab);
        assert_eq!(dict.asr_prompt(20, 200), "Typeless, MSIX, .env");
        let capped = dict.asr_prompt(3, 15);
        assert_eq!(capped, "Typeless, MSIX");
        assert!(capped.len() <= 15);
    }

}
