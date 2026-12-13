//! Opt-in sound-alike spelling for Latin names and split compounds.
//! Adapted from Hex v3.8.1 src/dictation/sound_alike.rs.
//! Copyright (c) 2026 Christopher Langton. MIT: docs/licenses/hex-vocab.md.
//!
//! Valley computes patches against the original transcript, not a second
//! pass over already-substituted aliases. Latin runs stop at Han boundaries.

use super::{safety, AliasEntry, AsciiProbe, Patch};
use regex::Regex;
use std::collections::HashSet;
use std::sync::OnceLock;
use unicode_normalization::UnicodeNormalization;

#[derive(Default)]
pub(super) struct Index {
    terms: Vec<Term>,
}

struct Term {
    text: String,
    letters: String,
    folded: String,
    key: SoundKey,
    name: bool,
    compound: bool,
}

fn latin(c: char) -> bool {
    if c.is_ascii() {
        return c.is_ascii_alphabetic();
    }
    static LATIN: OnceLock<Regex> = OnceLock::new();
    c.is_alphabetic()
        && LATIN
            .get_or_init(|| Regex::new(r"^\p{Latin}$").unwrap())
            .is_match(c.encode_utf8(&mut [0; 4]))
}

impl Index {
    pub(super) fn build(entries: &[AliasEntry]) -> Self {
        let mut seen = HashSet::new();
        let mut terms = Vec::new();
        for entry in entries {
            let text = entry.canonical.trim();
            if !(3..=32).contains(&text.chars().count())
                || !text.chars().all(latin)
                || !text.chars().any(char::is_lowercase)
                || !seen.insert(text)
                || safety::stopword(text)
            {
                continue;
            }
            let letters = letters(text);
            if !(3..=32).contains(&letters.len()) {
                continue;
            }
            let name = text.starts_with(char::is_uppercase);
            let compound = letters.len() >= 4
                && (text.chars().skip(1).any(char::is_uppercase) || (!name && letters.len() >= 6));
            if name || compound {
                terms.push(Term {
                    text: text.to_owned(),
                    name,
                    compound,
                    folded: folded(&letters),
                    key: SoundKey::new(&letters),
                    letters,
                });
            }
        }
        Self { terms }
    }

    /// Existing exact hits, ambiguous aliases, and technical strings are locked.
    pub(super) fn append<'a>(&'a self, text: &str, locked: &[bool], out: &mut Vec<Patch<'a>>) {
        if self.terms.is_empty() {
            return;
        }
        let words = words(text, locked);
        let mut i = 0;
        while i < words.len() {
            let word = &words[i];
            if word.locked {
                i += 1;
                continue;
            }
            let matched = self
                .compound_at(&words[i..], text)
                .or_else(|| self.name_at(&words, i, text).map(|t| (t, 1)));
            if let Some((term, span)) = matched {
                let last = &words[i + span - 1];
                // Keep apostrophes, possessives and adjacent Chinese byte-for-byte.
                out.push(Patch {
                    range: word.start..last.start + last.stem.len(),
                    canonical: term,
                    sound: true,
                });
                i += span;
            } else {
                i += 1;
            }
        }
    }

    fn compound_at(&self, words: &[Word<'_>], text: &str) -> Option<(&str, usize)> {
        let mut glued = String::new();
        let mut best = None;
        let mut tied = false;
        for (i, word) in words.iter().take(3).enumerate() {
            if word.locked
                || word.stem.chars().count() < 2
                || (i > 0
                    && (words[i - 1].possessive || &text[words[i - 1].end..word.start] != " "))
            {
                break;
            }
            glued.push_str(&letters(word.stem));
            if glued.len() > 34 {
                break;
            }
            if i == 0 {
                continue;
            }
            let probe = AsciiProbe::new(&glued);
            let key = SoundKey::new(&glued);
            for term in self.terms.iter().filter(|term| term.compound) {
                let distance = term.letters.len().abs_diff(glued.len());
                if distance > 4 {
                    continue;
                }
                let rank = if term.letters == glued {
                    0
                } else if term.letters.len() < 6 {
                    continue;
                } else if distance <= 1 && probe.distance(&term.letters) == 1 {
                    1
                } else if term.key.consonants == key.consonants {
                    let limit = if key.consonants.len() >= 4 { 4 } else { 2 };
                    let Some(edits) = edit_distance(&glued, &term.letters, limit) else {
                        continue;
                    };
                    1 + edits
                } else {
                    continue;
                };
                match best {
                    Some((target, span, score)) if score <= rank => {
                        if rank == score && (target != term.text || span != i + 1) {
                            tied = true;
                        }
                    }
                    _ => {
                        best = Some((term.text.as_str(), i + 1, rank));
                        tied = false;
                    }
                }
            }
        }
        best.filter(|_| !tied).map(|(term, span, _)| (term, span))
    }

    fn name_at(&self, words: &[Word<'_>], index: usize, text: &str) -> Option<&str> {
        let word = &words[index];
        if !word.stem.starts_with(char::is_uppercase)
            || !word.stem.chars().any(char::is_lowercase)
            || safety::stopword(word.stem)
        {
            return None;
        }
        let heard = letters(word.stem);
        if !(3..=32).contains(&heard.len()) {
            return None;
        }
        let opens = starts_sentence(word.start, text);
        let follows_capital = index > 0 && {
            let previous = &words[index - 1];
            previous.stem.starts_with(char::is_uppercase)
                && !starts_sentence(previous.start, text)
                && text[previous.end..word.start]
                    .chars()
                    .all(char::is_whitespace)
        };
        let spelling = folded(&heard);
        let sound = (!opens && !follows_capital).then(|| SoundKey::new(&heard));
        rank_best(self.terms.iter().filter_map(|term| {
            if !term.name {
                return None;
            }
            if term.folded == spelling {
                return Some((term.text.as_str(), 0));
            }
            if sound.as_ref()? != &term.key {
                return None;
            }
            edit_distance(&heard, &term.letters, 2).map(|edits| (term.text.as_str(), 1 + edits))
        }))
        .map(|(term, _)| term)
    }
}

struct Word<'a> {
    start: usize,
    end: usize,
    stem: &'a str,
    possessive: bool,
    locked: bool,
}

fn words<'a>(text: &'a str, locked: &[bool]) -> Vec<Word<'a>> {
    let mut words = Vec::new();
    let mut chars = text.char_indices().peekable();
    while let Some((start, c)) = chars.next() {
        if !latin(c) {
            continue;
        }
        while chars.next_if(|(_, c)| latin(*c)).is_some() {}
        let end = chars.peek().map_or(text.len(), |&(i, _)| i);
        let stem = &text[start..end];
        let next = text[end..].chars().next();
        let prev = text[..start].chars().next_back();
        let possessive = ["'s", "’s"].into_iter().any(|s| text[end..].starts_with(s));
        let protected = stem.len() > 128
            || locked[start..end].contains(&true)
            || safety::joined(text, start, end)
            || next.is_some_and(safety::word_char)
            || prev.is_some_and(safety::word_char)
            || (matches!(next, Some('\'' | '’'))
                && !possessive
                && text[end..].chars().nth(1).is_some_and(latin))
            || (matches!(prev, Some('\'' | '’'))
                && text[..start].chars().rev().nth(1).is_some_and(latin));
        words.push(Word {
            start,
            end,
            stem,
            possessive,
            locked: protected,
        });
    }
    words
}

fn starts_sentence(index: usize, text: &str) -> bool {
    text[..index]
        .chars()
        .rev()
        .find(|&c| !" \t\"“”'‘(（《「".contains(c))
        .is_none_or(|c| ".!?…:\n。！？：".contains(c))
}

/// The lowest-ranked term, or `None` when two different terms tie for it.
fn rank_best<'a>(candidates: impl Iterator<Item = (&'a str, usize)>) -> Option<(&'a str, usize)> {
    let mut best: Option<(&'a str, usize)> = None;
    let mut tied = false;
    for (term, rank) in candidates {
        match best {
            Some((current, current_rank)) if rank >= current_rank => {
                if rank == current_rank && term != current {
                    tied = true;
                }
            }
            _ => {
                best = Some((term, rank));
                tied = false;
            }
        }
    }
    (!tied).then_some(best).flatten()
}

/// Lowercase ASCII letters and digits, accents removed ("Žofie" → "zofie",
/// "Straße" → "strasse"). Letters with no ASCII base are dropped.
fn letters(word: &str) -> String {
    let mut out = String::with_capacity(word.len());
    for c in word.nfkd() {
        match c {
            'ß' => out.push_str("ss"),
            'æ' | 'Æ' => out.push_str("ae"),
            'œ' | 'Œ' => out.push_str("oe"),
            'ø' | 'Ø' => out.push('o'),
            'ł' | 'Ł' => out.push('l'),
            'đ' | 'Đ' => out.push('d'),
            'þ' | 'Þ' => out.push_str("th"),
            'ı' => out.push('i'),
            c if c.is_ascii_alphanumeric() => out.push(c.to_ascii_lowercase()),
            _ => {}
        }
    }
    out
}

/// Evens out spellings English names write interchangeably: "ph" is "f", "ck"
/// and a hard "c" are "k", "chr" is "kr", a soft "c" is "s", "ae" is "e", a
/// leading "ai" is "a", a final "ey", "ie" or "ee" is "i", any other "y" is
/// "i", a silent "h" goes, and doubled letters are single.
fn folded(letters: &str) -> String {
    let mut s: Vec<u8> = letters.as_bytes().to_vec();
    replace(&mut s, b"ph", b"f");
    replace(&mut s, b"chr", b"kr");
    replace(&mut s, b"ck", b"k");
    if s.starts_with(b"ai") {
        s.remove(1);
    }
    for i in 0..s.len() {
        if s[i] == b'c' {
            let next = s.get(i + 1).copied();
            if next == Some(b'h') {
                continue;
            }
            s[i] = if next.is_some_and(|n| b"eiy".contains(&n)) {
                b's'
            } else {
                b'k'
            };
        }
    }
    replace(&mut s, b"ae", b"e");
    for ending in [b"ey", b"ie", b"ee"] {
        if s.len() > 3 && s.ends_with(ending) {
            s.truncate(s.len() - 2);
            s.push(b'i');
            break;
        }
    }
    for c in &mut s {
        if *c == b'y' {
            *c = b'i';
        }
    }
    let mut kept: Vec<u8> = Vec::with_capacity(s.len());
    for i in 0..s.len() {
        let c = s[i];
        if c == b'h' && i > 0 {
            let previous = s[i - 1];
            let next = s.get(i + 1).copied();
            if is_vowel(previous) && !next.is_some_and(is_vowel) {
                continue;
            }
            if b"gkrdbjw".contains(&previous) {
                continue;
            }
        }
        if kept.last() == Some(&c) {
            continue;
        }
        kept.push(c);
    }
    String::from_utf8(kept).unwrap_or_default()
}

fn replace(s: &mut Vec<u8>, from: &[u8], to: &[u8]) {
    let mut out = Vec::with_capacity(s.len());
    let mut i = 0;
    while i < s.len() {
        if s[i..].starts_with(from) {
            out.extend_from_slice(to);
            i += from.len();
        } else {
            out.push(s[i]);
            i += 1;
        }
    }
    *s = out;
}

fn is_vowel(c: u8) -> bool {
    b"aeiou".contains(&c)
}

/// How a word sounds, roughly: Metaphone's consonants (Lawrence Philips,
/// 1990) with voicing kept, "chr" read as "kr" and "y" read as a vowel after
/// the first letter; plus the first vowel sound, whether the word ends on a
/// vowel sound, and how many vowel groups it has. Compounds compare only the
/// consonants.
#[derive(Debug, PartialEq, Eq)]
struct SoundKey {
    consonants: String,
    first_vowel: &'static str,
    ends_on_vowel: bool,
    syllables: usize,
}

impl SoundKey {
    fn new(letters: &str) -> Self {
        let w: Vec<u8> = letters.bytes().filter(u8::is_ascii_lowercase).collect();
        let vowelish = |i: usize| is_vowel(w[i]) || (w[i] == b'y' && i > 0);
        let mut start = 0;
        while start < w.len() && !vowelish(start) {
            start += 1;
        }
        let mut end = start;
        while end < w.len() && vowelish(end) {
            end += 1;
        }
        let first_vowel = vowel_sound(&w[start..end]);
        let mut tail = w.clone();
        if tail.len() > 2 && tail.last() == Some(&b'h') && is_vowel(tail[tail.len() - 2]) {
            tail.pop();
        }
        let ends_on_vowel = tail.last().is_some_and(|&last| {
            b"aiouy".contains(&last)
                || (last == b'e' && tail.len() > 1 && is_vowel(tail[tail.len() - 2]))
        });
        let mut groups = 0;
        let mut in_group = false;
        for (i, &c) in tail.iter().enumerate() {
            let vowel = is_vowel(c) || (c == b'y' && i > 0);
            if vowel && !in_group {
                groups += 1;
            }
            in_group = vowel;
        }
        if tail.len() > 2
            && tail.last() == Some(&b'e')
            && !is_vowel(tail[tail.len() - 2])
            && groups > 1
        {
            groups -= 1;
        }
        Self {
            consonants: consonants(&w),
            first_vowel,
            ends_on_vowel,
            syllables: groups,
        }
    }
}

fn vowel_sound(group: &[u8]) -> &'static str {
    const SOUNDS: &[(&[u8], &str)] = &[
        (b"a", "a"),
        (b"ai", "a"),
        (b"ay", "a"),
        (b"ae", "a"),
        (b"aa", "a"),
        (b"e", "e"),
        (b"ee", "e"),
        (b"ea", "e"),
        (b"ei", "e"),
        (b"ey", "e"),
        (b"eo", "e"),
        (b"i", "i"),
        (b"y", "i"),
        (b"ia", "i"),
        (b"ya", "i"),
        (b"ie", "i"),
        (b"yi", "i"),
        (b"io", "i"),
        (b"yo", "i"),
        (b"o", "o"),
        (b"oa", "o"),
        (b"oe", "o"),
        (b"au", "o"),
        (b"aw", "o"),
        (b"oi", "oi"),
        (b"oy", "oi"),
        (b"ou", "ou"),
        (b"ow", "ou"),
        (b"u", "u"),
        (b"ue", "u"),
        (b"oo", "u"),
        (b"ui", "u"),
    ];
    let find = |key: &[u8]| SOUNDS.iter().find(|(k, _)| *k == key).map(|(_, v)| *v);
    find(group)
        .or_else(|| find(&group[..group.len().min(2)]))
        .or_else(|| find(&group[..group.len().min(1)]))
        .unwrap_or("")
}

fn consonants(letters: &[u8]) -> String {
    let mut w = letters.to_vec();
    for (prefix, replacement) in [
        (&b"kn"[..], &b"n"[..]),
        (b"gn", b"n"),
        (b"pn", b"n"),
        (b"ae", b"e"),
        (b"wr", b"r"),
    ] {
        if w.starts_with(prefix) {
            w.splice(..prefix.len(), replacement.iter().copied());
            break;
        }
    }
    if w.first() == Some(&b'x') {
        w[0] = b's';
    }
    if w.starts_with(b"wh") {
        w.remove(1);
    }
    w.dedup_by(|b, a| a == b && *a != b'c');
    let at = |i: isize| -> Option<u8> { usize::try_from(i).ok().and_then(|i| w.get(i).copied()) };
    let vowel = |c: Option<u8>| c.is_some_and(|c| is_vowel(c) || c == b'y');
    let soft = |c: Option<u8>| c.is_some_and(|c| b"eiy".contains(&c));
    let mut out: Vec<u8> = Vec::new();
    for (i, &c) in w.iter().enumerate() {
        let i = i as isize;
        let next = at(i + 1);
        let previous = at(i - 1);
        if is_vowel(c) || (c == b'y' && i > 0) {
            if i == 0 {
                out.push(c);
            }
            continue;
        }
        match c {
            b'b' => {
                if !(previous == Some(b'm') && i as usize == w.len() - 1) {
                    out.push(b'b');
                }
            }
            b'c' => {
                if next == Some(b'h') {
                    out.push(if previous == Some(b's') || at(i + 2) == Some(b'r') {
                        b'k'
                    } else {
                        b'x'
                    });
                } else if next == Some(b'i') && at(i + 2) == Some(b'a') {
                    out.push(b'x');
                } else if soft(next) {
                    if previous != Some(b's') {
                        out.push(b's');
                    }
                } else {
                    out.push(b'k');
                }
            }
            b'd' => out.push(if next == Some(b'g') && soft(at(i + 2)) {
                b'j'
            } else {
                b'd'
            }),
            b'g' => {
                if next == Some(b'h') && !(i as usize + 2 >= w.len() || vowel(at(i + 2))) {
                    continue;
                }
                if next == Some(b'n') && i as usize + 2 == w.len() {
                    continue;
                }
                if previous == Some(b'd') && soft(next) {
                    continue;
                }
                out.push(if soft(next) { b'j' } else { b'g' });
            }
            b'h' => {
                if previous.is_some_and(|p| b"cspgt".contains(&p)) {
                    continue;
                }
                if i > 0 && !vowel(next) {
                    continue;
                }
                out.push(b'h');
            }
            b'k' => {
                if previous != Some(b'c') {
                    out.push(b'k');
                }
            }
            b'p' => out.push(if next == Some(b'h') { b'f' } else { b'p' }),
            b'q' => out.push(b'k'),
            b's' => out.push(
                if next == Some(b'h')
                    || (next == Some(b'i') && matches!(at(i + 2), Some(b'o' | b'a')))
                {
                    b'x'
                } else {
                    b's'
                },
            ),
            b't' => {
                if next == Some(b'i') && matches!(at(i + 2), Some(b'o' | b'a')) {
                    out.push(b'x');
                } else if next == Some(b'h') {
                    out.push(b'0');
                } else if !(next == Some(b'c') && at(i + 2) == Some(b'h')) {
                    out.push(b't');
                }
            }
            b'w' => {
                if vowel(next) {
                    out.push(b'w');
                }
            }
            b'x' => out.extend_from_slice(b"ks"),
            b'y' => {
                if vowel(next) {
                    out.push(b'y');
                }
            }
            b'z' => out.push(b's'),
            _ => out.push(c),
        }
    }
    out.dedup();
    String::from_utf8(out).unwrap_or_default()
}

/// Edits (insert, delete, substitute, swap two neighbours) from `a` to `b`,
/// or `None` past `limit`.
fn edit_distance(a: &str, b: &str, limit: usize) -> Option<usize> {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    if a.len().abs_diff(b.len()) > limit {
        return None;
    }
    let mut d = vec![vec![0usize; b.len() + 1]; a.len() + 1];
    for (i, row) in d.iter_mut().enumerate() {
        row[0] = i;
    }
    for (j, cell) in d[0].iter_mut().enumerate() {
        *cell = j;
    }
    for i in 1..=a.len() {
        for j in 1..=b.len() {
            let substitute = d[i - 1][j - 1] + usize::from(a[i - 1] != b[j - 1]);
            d[i][j] = (d[i - 1][j] + 1).min(d[i][j - 1] + 1).min(substitute);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                d[i][j] = d[i][j].min(d[i - 2][j - 2] + 1);
            }
        }
    }
    let edits = d[a.len()][b.len()];
    (edits <= limit).then_some(edits)
}
