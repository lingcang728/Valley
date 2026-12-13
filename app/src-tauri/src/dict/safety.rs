//! Adapted from Hex v3.8.1 correction_pairs.rs / short_terms.rs / text_replacements.rs.
//! Copyright (c) 2026 Christopher Langton. MIT: docs/licenses/hex-vocab.md.

use super::{ascii_compact, is_han, levenshtein_ascii, norm_key, phonetic_skeleton};
use regex::Regex;
use std::sync::OnceLock;
use unicode_normalization::char::is_combining_mark;

pub(super) fn word_char(c: char) -> bool {
    if c.is_ascii() {
        return c.is_alphanumeric() || c == '_';
    }
    if is_han(c) {
        return false;
    }
    static UNSPACED: OnceLock<Regex> = OnceLock::new();
    let unspaced = UNSPACED.get_or_init(|| {
        Regex::new(r"^[\p{Han}\p{Hiragana}\p{Katakana}\p{Hangul}\p{Thai}\p{Lao}\p{Khmer}\p{Myanmar}\p{Tibetan}]$").unwrap()
    });
    (c.is_alphanumeric() || is_combining_mark(c)) && !unspaced.is_match(c.encode_utf8(&mut [0; 4]))
}

/// An English token may touch Chinese prose, but not an identifier, file, flag or handle.
/// The shared text guard covers whole URLs, paths, etc.; this catches bare fragments.
pub(crate) fn joined(text: &str, start: usize, end: usize) -> bool {
    let mut left = text[..start].chars().rev();
    let mut right = text[end..].chars();
    let prev = left.next();
    let next = right.next();
    let tight = |c: char| "_/@\\#=$~+&<>*|".contains(c) || c == '\x60';
    let connector = |c: char| ".-:".contains(c);
    prev.is_some_and(tight)
        || next.is_some_and(tight)
        || prev == Some('-')
        || (prev.is_some_and(connector) && left.next().is_some_and(word_char))
        || (next.is_some_and(connector) && right.next().is_some_and(word_char))
}

/// Never turn an ordinary word like "next" or "一个" into a global substitution.
/// A formatting alias ("git hub" → GitHub) is not a substitution. A lone Han character is never an alias.
pub(super) fn alias_error(alias: &str, canonical: &str) -> Option<&'static str> {
    let trimmed = alias.trim();
    if trimmed.is_empty() || norm_key(trimmed) == norm_key(canonical) {
        return None;
    }
    if trimmed.chars().filter(|c| c.is_alphanumeric()).count() < 2 {
        return Some("别名太短，请填写至少两个字或字母");
    }
    if trimmed.chars().all(|c| c.is_ascii_alphabetic()) && stopword(trimmed) {
        return Some("这是常用英文词，请补上前后词，避免误改普通句子");
    }
    if trimmed.chars().all(is_han) && HARD_HAN_STOPWORDS.contains(&trimmed) {
        return Some("这是常用中文词，请补上前后词，避免误改普通句子");
    }
    None
}

pub(super) fn stopword(word: &str) -> bool {
    let lower = word.to_ascii_lowercase();
    SHORT_ENGLISH_STOPWORDS
        .binary_search(&lower.as_str())
        .is_ok()
        || LONGER_PROSE_STOPWORDS
            .binary_search(&lower.as_str())
            .is_ok()
}

fn letters_only(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_alphabetic())
        .flat_map(char::to_lowercase)
        .collect()
}

/// Misheard spellings are applied unconditionally once promoted (after 2 separate
/// consistent edits with no conflicts). Allow plausible Latin/alphanumeric terms
/// and non-stopword multi-character Chinese corrections, while blocking stopwords,
/// single-character edits, number-only changes, and unrelated prose rewrites.
pub(super) fn may_promote(wrong: &str, right: &str) -> bool {
    let wrong = wrong.trim();
    let right = right.trim();
    if alias_error(wrong, right).is_some()
        || [wrong, right].iter().any(|s| {
            s.chars().count() > 32
                || !s.chars().any(char::is_alphabetic)
                || !s
                    .chars()
                    .all(|c| c.is_alphanumeric() || matches!(c, ' ' | '-' | '_' | '.' | '\'' | '’'))
        })
        || wrong.split_whitespace().count() > 4
        || right.split_whitespace().count() > 3
    {
        return false;
    }
    // Block pure number/version swaps like "4pm → 5pm" or "v1 → v2".
    if (wrong.chars().any(|c| c.is_ascii_digit()) || right.chars().any(|c| c.is_ascii_digit()))
        && letters_only(wrong) == letters_only(right)
    {
        return false;
    }

    let wrong_han = wrong.chars().any(is_han);
    let right_han = right.chars().any(is_han);
    if wrong_han {
        if HARD_HAN_STOPWORDS.contains(&wrong) || PROMOTE_BLOCKED_HAN.contains(&wrong) {
            return false;
        }
        let w_len = wrong.chars().filter(|c| !c.is_whitespace()).count();
        let r_len = right.chars().filter(|c| !c.is_whitespace()).count();
        if w_len < 2 {
            return false;
        }
        if right_han {
            return (2..=8).contains(&w_len)
                && (2..=8).contains(&r_len)
                && w_len.abs_diff(r_len) <= 1;
        }
        // Chinese mishearing corrected to an English/alphanumeric proper term (e.g. 克劳德代码 → Claude Code).
        let r_alnum = right.chars().filter(|c| c.is_ascii_alphanumeric()).count();
        return w_len <= 12 && r_alnum >= 2 && right.chars().any(|c| c.is_ascii_alphabetic());
    }

    if right_han
        || stopword(wrong)
        || wrong.split_whitespace().all(|w| {
            CLOSED_FUNCTION_WORDS
                .binary_search(&w.to_ascii_lowercase().as_str())
                .is_ok()
        })
        || !right.chars().any(|c| c.is_ascii_alphabetic())
    {
        return false;
    }

    let (heard, term) = (ascii_compact(wrong), ascii_compact(right));
    let min_len = heard.len().min(term.len());
    let max_len = heard.len().max(term.len());
    if min_len < 3 || heard.len().abs_diff(term.len()) > (max_len / 3).max(1) {
        return false;
    }
    let distance = levenshtein_ascii(&heard, &term);
    if max_len < 4 {
        return distance <= 1 && right.chars().any(|c| c.is_ascii_uppercase());
    }
    if distance <= max_len / 3 {
        return true;
    }
    let a = phonetic_skeleton(&heard);
    let b = phonetic_skeleton(&term);
    distance <= max_len / 2 && a.len().min(b.len()) >= 3 && levenshtein_ascii(&a, &b) <= 1
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_plausible_confusions_auto_promote() {
        for list in [
            SHORT_ENGLISH_STOPWORDS,
            LONGER_PROSE_STOPWORDS,
            CLOSED_FUNCTION_WORDS,
        ] {
            assert!(list.windows(2).all(|w| w[0] < w[1]));
        }
        for (wrong, right) in [
            ("tabless", "Typeless"),
            ("tabless", "typeless"),
            ("zepp dock", "zeppdock"),
            ("cloud code", "Claude Code"),
            ("JetHub", "GitHub"),
            ("quadrant", "Qdrant"),
            ("next js", "Next.js"),
            ("Gemini for", "Gemini 4"),
            ("精神", "轻声"),
            ("轻生", "轻声"),
            ("克劳德代码", "Claude Code"),
        ] {
            assert!(may_promote(wrong, right), "{wrong} → {right}");
        }
        for (wrong, right) in [
            ("next", "Next.js"),
            ("about", "Abot"),
            ("the", "Theo"),
            ("4pm", "5pm"),
            ("v1", "v2"),
            ("普通", "普通话"),
            ("普通", "名词"),
            ("一个", "一格"),
            ("在", "再"),
            ("sender", "Folder"),
            ("some", "Same"),
        ] {
            assert!(!may_promote(wrong, right), "{wrong} → {right}");
        }
    }
}

const HARD_HAN_STOPWORDS: &[&str] = &[
    "一个", "一些", "一下", "一点", "不是", "不能", "不要", "不会",
    "没有", "可以", "就是", "只是", "还是", "还有", "或者", "而且",
    "但是", "因为", "所以", "如果", "虽然", "然后", "已经", "这个",
    "那个", "这些", "那些", "这样", "那样", "这里", "那里", "什么",
    "怎么", "为什么", "我们", "你们", "他们", "她们", "它们",
];

const PROMOTE_BLOCKED_HAN: &[&str] = &[
    "一起", "一直", "一般", "一样", "不过", "可能", "现在", "时候",
    "自己", "大家", "知道", "觉得", "应该", "需要", "问题", "时间",
    "地方", "东西", "今天", "明天", "昨天", "非常", "比较", "普通", "正常",
];

const SHORT_ENGLISH_STOPWORDS: &[&str] = &[
    "a", "act", "add", "age", "ago", "aid", "aim", "air", "all", "also", "am", "an", "and", "any",
    "are", "area", "arm", "army", "art", "as", "ask", "at", "away", "baby", "back", "bad", "bag",
    "ball", "band", "bank", "bar", "base", "bath", "be", "bear", "beat", "bed", "been", "bell",
    "belt", "best", "bet", "bid", "big", "bill", "bird", "bit", "blow", "blue", "boat", "body",
    "bond", "bone", "book", "born", "boss", "both", "bowl", "box", "boy", "bug", "burn", "bus",
    "busy", "but", "buy", "by", "cab", "call", "calm", "came", "camp", "can", "cap", "car", "card",
    "care", "case", "cash", "cast", "cat", "cell", "chat", "chip", "city", "club", "coal", "coat",
    "code", "cold", "come", "cook", "cool", "cope", "copy", "core", "cost", "cow", "crew", "crop",
    "cry", "cup", "cut", "dad", "dark", "data", "date", "dawn", "day", "days", "dead", "deal",
    "dear", "debt", "deep", "deny", "desk", "dial", "did", "die", "diet", "dig", "dim", "dip",
    "dirt", "disc", "disk", "do", "does", "dog", "done", "door", "dose", "dot", "down", "draw",
    "drew", "drop", "dry", "dual", "due", "dust", "duty", "each", "ear", "earn", "ease", "east",
    "easy", "eat", "edge", "edit", "egg", "else", "end", "era", "even", "ever", "exit", "eye",
    "face", "fact", "fail", "fair", "fall", "fan", "far", "farm", "fast", "fat", "fate", "fear",
    "fed", "fee", "feed", "feel", "feet", "fell", "felt", "few", "file", "fill", "film", "find",
    "fine", "fire", "firm", "fish", "fit", "five", "fix", "flat", "flew", "flow", "fly", "fog",
    "folk", "food", "foot", "for", "form", "fort", "four", "fox", "free", "from", "fuel", "full",
    "fun", "fund", "fur", "gain", "game", "gap", "gas", "gate", "gave", "gear", "gene", "get",
    "gift", "girl", "give", "glad", "go", "goal", "goes", "gold", "gone", "good", "got", "gray",
    "grew", "grey", "grow", "gulf", "gum", "gun", "guy", "gym", "had", "hair", "half", "hall",
    "ham", "hand", "hang", "hard", "harm", "has", "hat", "hate", "have", "he", "head", "hear",
    "heat", "held", "help", "hen", "her", "here", "hero", "hey", "hi", "high", "hill", "him",
    "hip", "hire", "his", "hit", "hold", "hole", "home", "hop", "hope", "host", "hot", "hour",
    "how", "hug", "huge", "hung", "hunt", "hurt", "hut", "i", "iam", "ice", "idea", "if", "ill",
    "in", "inch", "info", "ink", "inn", "into", "iron", "is", "it", "item", "its", "jam", "jar",
    "jaw", "jet", "job", "join", "joy", "jug", "jump", "jury", "just", "keen", "keep", "kept",
    "key", "kick", "kid", "kind", "king", "knee", "knew", "know", "lack", "lady", "laid", "lake",
    "land", "lane", "last", "late", "law", "lay", "lead", "left", "leg", "less", "let", "lie",
    "life", "lift", "like", "line", "link", "lip", "list", "live", "load", "loan", "lock", "log",
    "long", "look", "lose", "loss", "lost", "lot", "love", "low", "luck", "mad", "made", "mail",
    "main", "make", "male", "man", "many", "map", "mass", "may", "me", "meal", "mean", "meat",
    "meet", "men", "menu", "mere", "mile", "milk", "mill", "mind", "mine", "miss", "mix", "mode",
    "mom", "mood", "moon", "more", "most", "move", "much", "mud", "must", "my", "name", "navy",
    "near", "neck", "need", "net", "new", "news", "next", "nice", "nine", "no", "none", "noon",
    "nor", "nose", "not", "note", "now", "of", "off", "oil", "ok", "okay", "old", "on", "once",
    "one", "only", "onto", "open", "or", "oral", "our", "out", "over", "own", "pace", "pack",
    "pad", "page", "paid", "pain", "pair", "palm", "pan", "park", "part", "pass", "past", "path",
    "pay", "peak", "pen", "per", "pet", "pick", "pie", "pig", "pin", "pink", "pipe", "pit", "plan",
    "play", "plot", "plug", "plus", "poem", "poet", "poll", "pool", "poor", "pop", "port", "post",
    "pot", "pull", "pure", "push", "put", "quit", "race", "rail", "rain", "rank", "rare", "rate",
    "raw", "read", "real", "rear", "red", "rely", "rent", "rest", "rice", "rich", "rid", "ride",
    "ring", "rise", "risk", "road", "rock", "rod", "role", "roll", "roof", "room", "root", "rope",
    "rose", "row", "rub", "rule", "run", "rush", "sad", "safe", "said", "sake", "sale", "salt",
    "same", "sand", "save", "say", "sea", "seat", "see", "seed", "seek", "seem", "seen", "self",
    "sell", "send", "sent", "set", "she", "ship", "shop", "shot", "show", "shut", "sick", "side",
    "sign", "sir", "sit", "site", "six", "size", "skin", "sky", "slip", "slow", "snow", "so",
    "soft", "soil", "sold", "sole", "some", "son", "song", "soon", "sort", "soul", "spot", "star",
    "stay", "step", "stop", "such", "suit", "sum", "sun", "sure", "sync", "tab", "tabs", "tail",
    "take", "tale", "talk", "tall", "tank", "tap", "tape", "task", "tax", "tea", "team", "tell",
    "ten", "tend", "term", "test", "text", "than", "that", "the", "them", "then", "they", "thin",
    "this", "thus", "tide", "tie", "tier", "till", "time", "tiny", "tip", "to", "toe", "told",
    "toll", "ton", "tone", "too", "took", "tool", "top", "tour", "town", "toy", "tree", "trip",
    "true", "try", "tune", "turn", "twin", "two", "type", "unit", "up", "upon", "us", "use",
    "used", "user", "uses", "van", "vary", "vast", "very", "via", "view", "vote", "wage", "wait",
    "wake", "walk", "wall", "want", "war", "ward", "warm", "warn", "was", "wash", "wave", "way",
    "ways", "we", "weak", "wear", "week", "well", "went", "were", "west", "wet", "what", "when",
    "who", "whom", "why", "wide", "wife", "wild", "will", "win", "wind", "wine", "wing", "wire",
    "wise", "wish", "with", "won", "wood", "word", "wore", "work", "worn", "wrap", "yard", "yeah",
    "year", "yes", "yet", "you", "your", "zero", "zip", "zone",
];

const LONGER_PROSE_STOPWORDS: &[&str] = &[
    "about",
    "above",
    "across",
    "actually",
    "after",
    "again",
    "against",
    "almost",
    "along",
    "already",
    "always",
    "among",
    "another",
    "around",
    "because",
    "before",
    "behind",
    "being",
    "below",
    "between",
    "both",
    "bring",
    "build",
    "change",
    "check",
    "clear",
    "close",
    "could",
    "course",
    "doing",
    "during",
    "early",
    "either",
    "enough",
    "every",
    "first",
    "found",
    "going",
    "great",
    "group",
    "hello",
    "house",
    "however",
    "human",
    "large",
    "later",
    "learn",
    "leave",
    "light",
    "little",
    "local",
    "might",
    "money",
    "month",
    "morning",
    "never",
    "night",
    "nothing",
    "number",
    "often",
    "order",
    "other",
    "paper",
    "party",
    "people",
    "person",
    "place",
    "plant",
    "please",
    "point",
    "power",
    "quite",
    "ready",
    "really",
    "right",
    "round",
    "second",
    "several",
    "shall",
    "short",
    "should",
    "since",
    "small",
    "something",
    "sound",
    "spell",
    "start",
    "state",
    "still",
    "story",
    "study",
    "table",
    "thank",
    "thanks",
    "their",
    "there",
    "these",
    "thing",
    "things",
    "think",
    "third",
    "those",
    "though",
    "three",
    "through",
    "today",
    "together",
    "tomorrow",
    "under",
    "until",
    "using",
    "water",
    "where",
    "which",
    "while",
    "whole",
    "without",
    "woman",
    "women",
    "world",
    "would",
    "write",
    "wrong",
    "years",
    "yesterday",
    "young",
];

const CLOSED_FUNCTION_WORDS: &[&str] = &[
    "a", "all", "also", "am", "an", "and", "any", "are", "as", "at", "be", "been", "both", "but",
    "by", "can", "could", "did", "do", "does", "each", "either", "for", "from", "had", "has",
    "have", "he", "her", "here", "him", "his", "how", "i", "if", "in", "into", "is", "it", "its",
    "just", "may", "me", "might", "must", "my", "no", "nor", "not", "now", "of", "off", "on",
    "once", "one", "only", "onto", "or", "our", "out", "over", "she", "should", "so", "some",
    "such", "than", "that", "the", "their", "them", "then", "there", "these", "they", "this",
    "those", "through", "to", "too", "under", "until", "up", "upon", "us", "very", "was", "we",
    "were", "what", "when", "where", "which", "while", "who", "whom", "why", "will", "with",
    "without", "would", "yet", "you", "your",
];
