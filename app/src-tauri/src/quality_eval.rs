//! Offline regression test for the actual rules + dictionary + layout pipeline.
//! These are synthetic ASR strings, not microphone/model accuracy measurements.
use crate::{
    dict::{AliasEntry, Matcher},
    text,
};
use serde::Deserialize;
use std::{collections::HashSet, hint::black_box, time::Instant};

#[derive(Deserialize)]
struct Corpus {
    entries: Vec<AliasEntry>,
    cases: Vec<Case>,
}

#[derive(Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
enum Group {
    Target,
    Distractor,
    Unchanged,
}

#[derive(Deserialize)]
struct Case {
    id: String,
    group: Group,
    raw: String,
    reference: String,
    #[serde(default)]
    terms: Vec<String>,
}

/// Unicode scalar values, including spaces, case and punctuation. No folding.
fn edits(reference: &str, actual: &str) -> usize {
    let chars: Vec<_> = actual.chars().collect();
    let mut row: Vec<usize> = (0..=chars.len()).collect();
    for (i, a) in reference.chars().enumerate() {
        let mut diagonal = row[0];
        row[0] = i + 1;
        for (j, &b) in chars.iter().enumerate() {
            let previous = row[j + 1];
            row[j + 1] = (diagonal + usize::from(a != b)).min(1 + previous.min(row[j]));
            diagonal = previous;
        }
    }
    row[chars.len()]
}

/// Exact internal spaces/casing and complete boundaries, not substring hits.
fn count_term(text: &str, term: &str) -> usize {
    let boundary = |c: char| !c.is_alphanumeric() && c != '_';
    text.match_indices(term)
        .filter(|(i, _)| {
            text[..*i].chars().next_back().is_none_or(boundary)
                && text[*i + term.len()..].chars().next().is_none_or(boundary)
        })
        .count()
}

#[derive(Default)]
struct Score {
    edits: usize,
    exact: usize,
    terms: usize,
    spurious: usize,
}

impl Score {
    fn add(&mut self, case: &Case, actual: &str) {
        self.edits += edits(&case.reference, actual);
        self.exact += usize::from(actual == case.reference);
        for term in &case.terms {
            let expected = count_term(&case.reference, term);
            let found = count_term(actual, term);
            self.terms += expected.min(found);
            self.spurious += found.saturating_sub(expected);
        }
    }
}

#[test]
fn strict_scoring() {
    assert_eq!(edits("甲乙", "甲丙乙"), 1);
    assert_eq!(edits("中🙂a", "中A"), 2);
    assert_eq!(edits("Visual Studio", "visualStudio"), 2);
    assert_eq!(
        count_term("Visual Studio、Visual Studio!", "Visual Studio"),
        2
    );
    for wrong in [
        "visual studio",
        "VisualStudio",
        "Visual StudioX",
        "MyVisual Studio",
        "使用Visual Studio",
    ] {
        assert_eq!(count_term(wrong, "Visual Studio"), 0);
    }
}

#[test]
fn synthetic() {
    // The optional external fixture is provided explicitly by the CLI. Never
    // read the installed dictionary, history or recordings, or print input text.
    let json = match std::env::var_os("VALLEY_QUALITY_FIXTURE") {
        Some(path) => std::fs::read_to_string(path).expect("cannot read corpus"),
        None => include_str!("../tests/fixtures/quality.json").to_owned(),
    };
    let Ok(corpus) = serde_json::from_str::<Corpus>(&json) else {
        panic!("invalid corpus format")
    };
    let matcher = Matcher::build(&corpus.entries);
    let process = |raw: &str| {
        let (aliased, _) = matcher.apply(&text::normalize(raw));
        text::join_parts(&[aliased])
    };

    let mut ids = HashSet::new();
    let (mut before, mut after) = (Score::default(), Score::default());
    let mut reference_chars = 0;
    let mut required = 0;
    let mut distractors = 0;
    let mut false_corrections = 0;
    let mut unchanged = 0;
    let mut retained = 0;
    let mut failed = Vec::new();
    for (index, case) in corpus.cases.iter().enumerate() {
        assert!(
            !case.id.trim().is_empty() && ids.insert(&case.id),
            "empty/duplicate ID"
        );
        assert!(!case.reference.is_empty(), "empty reference");
        let mut terms = HashSet::new();
        for term in &case.terms {
            assert!(
                !term.trim().is_empty() && terms.insert(term),
                "invalid term"
            );
            let total = count_term(&case.reference, term);
            assert!(
                total > 0,
                "reference missing exact term in row {}",
                index + 1
            );
            required += total;
        }
        reference_chars += case.reference.chars().count();
        let output = process(&case.raw);
        before.add(case, &case.raw);
        after.add(case, &output);
        if case.group != Group::Target {
            assert!(case.raw == case.reference, "control must be unchanged");
        }
        match case.group {
            Group::Target => {}
            Group::Distractor => {
                distractors += 1;
                false_corrections += usize::from(output != case.raw);
            }
            Group::Unchanged => {
                unchanged += 1;
                retained += usize::from(output == case.raw);
            }
        }
        if output != case.reference {
            failed.push(index + 1);
        }
    }
    assert!(
        reference_chars > 0 && required > 0 && distractors > 0 && unchanged > 0,
        "need labeled terms, distractors and unchanged controls"
    );

    // Every case was exercised above. Timing excludes compilation, model I/O,
    // dictionary indexing and scoring. Each sample is one warm text pass.
    let mut times = Vec::new();
    for _ in 0..31 {
        for case in &corpus.cases {
            let start = Instant::now();
            black_box(process(black_box(&case.raw)));
            times.push(start.elapsed().as_nanos());
        }
    }
    times.sort_unstable();
    let metrics = |score: &Score| {
        serde_json::json!({
            "exact": score.exact, "strict_terms": score.terms, "extra_terms": score.spurious,
            "char_edits": score.edits, "cer": score.edits as f64 / reference_chars as f64
        })
    };
    let report = serde_json::json!({
        "pipeline": "text-only", "cases": ids.len(), "reference_chars": reference_chars,
        "required_terms": required, "before": metrics(&before), "after": metrics(&after),
        "distractors": distractors, "false_corrections": false_corrections,
        "unchanged": unchanged, "retained": retained, "failed_rows": failed,
        "warm_ns": {"n": times.len(), "p50": times[times.len()/2],
                    "p95": times[(times.len()*95).div_ceil(100)-1]}
    });
    println!("VALLEY_QUALITY {report}");
    assert!(failed.is_empty(), "unexpected output in rows {failed:?}");
}
