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

/// Never turn an ordinary word like "next" into Next.js. A formatting alias
/// ("git hub" → GitHub) is not a substitution. A lone Han character is never an alias.
pub(super) fn alias_error(alias: &str, canonical: &str) -> Option<&'static str> {
    if alias.trim().is_empty() || norm_key(alias) == norm_key(canonical) {
        return None;
    }
    if alias.chars().filter(|c| c.is_alphanumeric()).count() < 2 {
        return Some("别名太短，请填写至少两个字或字母");
    }
    if alias.chars().all(|c| c.is_ascii_alphabetic()) && stopword(alias) {
        return Some("这是常用英文词，请补上前后词，避免误改普通句子");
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

/// Misheard spellings are applied unconditionally once promoted. Require a
/// plausible Latin proper name, not a translation, a number change or an edit
/// to ordinary prose. Other short corrections can still be reviewed manually.
pub(super) fn may_promote(wrong: &str, right: &str) -> bool {
    if !right.chars().any(|c| c.is_ascii_uppercase())
        || [wrong, right].iter().any(|s| {
            s.len() > 32
                || !s
                    .chars()
                    .all(|c| c.is_ascii_alphabetic() || matches!(c, ' ' | '-'))
        })
        || wrong.split_whitespace().count() > 4
        || right.split_whitespace().count() > 3
        || stopword(wrong)
        || wrong.split_whitespace().all(|w| {
            CLOSED_FUNCTION_WORDS
                .binary_search(&w.to_ascii_lowercase().as_str())
                .is_ok()
        })
    {
        return false;
    }
    let (heard, term) = (ascii_compact(wrong), ascii_compact(right));
    let len = heard.len().max(term.len());
    if heard.len().min(term.len()) < 4 || heard.len().abs_diff(term.len()) > len / 3 {
        return false;
    }
    let distance = levenshtein_ascii(&heard, &term);
    if distance <= len / 3 {
        return true;
    }
    let a = phonetic_skeleton(&heard);
    let b = phonetic_skeleton(&term);
    distance <= len / 2 && a.len().min(b.len()) >= 3 && levenshtein_ascii(&a, &b) <= 1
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
            ("cloud code", "Claude Code"),
            ("JetHub", "GitHub"),
            ("quadrant", "Qdrant"),
        ] {
            assert!(may_promote(wrong, right), "{wrong} → {right}");
        }
        for (wrong, right) in [
            ("next", "Next.js"),
            ("about", "Abot"),
            ("the", "Theo"),
            ("4pm", "5pm"),
            ("普通", "普通话"),
            ("sender", "Folder"),
            ("some", "Same"),
            ("tabless", "typeless"),
        ] {
            assert!(!may_promote(wrong, right), "{wrong} → {right}");
        }
    }
}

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
