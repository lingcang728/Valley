//! Synthetic regression cases, including examples adapted from Hex v3.8.1
//! sound_alike_tests.rs. MIT: docs/licenses/hex-vocab.md.
use super::*;

fn entry(canonical: &str, aliases: &[&str]) -> AliasEntry {
    AliasEntry {
        canonical: canonical.to_owned(),
        aliases: aliases.iter().map(|s| s.to_string()).collect(),
    }
}

fn sounds(names: &[&str]) -> Matcher {
    let entries = names.iter().map(|s| entry(s, &[])).collect::<Vec<_>>();
    Matcher::with_sounds(&entries, true)
}

#[test]
fn legacy_dictionary_defaults_to_exact_and_roundtrips_the_opt_in() {
    let legacy: DictionaryFile = serde_json::from_str(
        r#"{"entries":[{"canonical":"Vercel"}],"decisions":{"accept":{},"canonical":{}}}"#,
    )
    .unwrap();
    assert!(!legacy.decisions.sound_alike);
    let mut state = State {
        base: legacy.entries,
        decisions: Some(legacy.decisions),
        ..Default::default()
    };
    let input = "用 git hub 对比 type skript 和 mark down，再部署到Versal吧";
    state.rebuild();
    let toggled = state.snapshot(
        vec![],
        Decisions {
            sound_alike: true,
            ..Default::default()
        },
    );
    assert_eq!(
        toggled.entries, state.base,
        "toggling must not replace an old dictionary snapshot"
    );
    assert_eq!(
        state.matcher.apply(input).0,
        "用 GitHub 对比 type skript 和 Markdown，再部署到Versal吧"
    );

    let mut options = state.decisions.take().unwrap();
    options.sound_alike = true;
    state.decisions = serde_json::from_slice(&serde_json::to_vec(&options).unwrap()).unwrap();
    state.rebuild();
    let (written, hits) = state.matcher.apply(input);
    assert_eq!(
        written,
        "用 GitHub 对比 TypeScript 和 Markdown，再部署到Vercel吧"
    );
    assert_eq!(hits, ["GitHub", "TypeScript", "Markdown", "Vercel"]);
    let parts = state.matcher.preview(input);
    assert_eq!(parts.iter().filter(|p| p.sound).count(), 2);
    assert_eq!(
        parts.iter().map(|p| p.text.as_str()).collect::<String>(),
        input
    );
    assert_eq!(
        parts
            .iter()
            .map(|p| p.hit.as_deref().unwrap_or(&p.text))
            .collect::<String>(),
        written
    );
    assert_eq!(state.matcher.apply(&written).0, written);
}

#[test]
fn exact_is_non_recursive_and_reserves_canonicals_and_conflicts() {
    let entries = [
        entry("Next.js", &["next", "next js"]),
        entry("OpenCode", &["open code"]),
        entry("Open Code Hub", &[]),
        entry("AlphaTool", &["apla tool", "apla", "beta tool"]),
        entry("Beta Tool", &["apla tool"]),
        entry("Stacey", &["alias first"]),
        entry("Stacy", &["alias second"]),
        entry("Samantha", &["S"]),
    ];
    let m = Matcher::with_sounds(&entries, true);
    for (raw, expected) in [
        (
            "Next.js next next.js，next js",
            "Next.js next next.js，Next.js",
        ),
        (
            "用 open code 和 Open Code Hub",
            "用 OpenCode 和 Open Code Hub",
        ),
        ("apla tool 和 apla", "apla tool 和 AlphaTool"),
        ("用 beta tool 再测 Beta Tool", "用 Beta Tool 再测 Beta Tool"),
        ("问Stacy和Stacey", "问Stacy和Stacey"),
        ("S", "S"),
    ] {
        assert_eq!(m.apply(raw).0, expected, "{raw}");
        let mut reversed = entries.clone();
        reversed.reverse();
        assert_eq!(Matcher::with_sounds(&reversed, true).apply(raw).0, expected);
    }
}

#[test]
fn mixed_script_patches_preserve_original_offsets_possessives_and_punctuation() {
    let m = sounds(&[
        "Stacey",
        "Katherine",
        "Vercel",
        "OpenCode",
        "HiveMind",
        "SvelteKit",
        "kubectl",
        "José",
    ]);
    for (raw, expected) in [
        (
            "请Stacy联系Catherine’s团队。",
            "请Stacey联系Katherine’s团队。",
        ),
        ("🚀请用Versal部署，Versal。", "🚀请用Vercel部署，Vercel。"),
        (
            "比较open code和hive mine两个例子",
            "比较OpenCode和HiveMind两个例子",
        ),
        ("测试 svelt kit 和 kube ctl", "测试 SvelteKit 和 kubectl"),
        ("运行cube cuttle吧。", "运行kubectl吧。"),
        ("联系Jose。", "联系José。"),
        ("open中文code 和 open\ncode", "open中文code 和 open\ncode"),
    ] {
        assert_eq!(m.apply(raw).0, expected, "{raw}");
    }
    let m = sounds(&["Stacey", "Stacie"]);
    assert_eq!(m.apply("问Stacy。").0, "问Stacy。");
}

#[test]
fn do_not_change_code_boundaries_names_in_titles_or_acronyms() {
    let m = Matcher::with_sounds(
        &[
            entry("Stacey", &[]),
            entry("Vercel", &[]),
            entry("GitHub", &["git hub"]),
            entry("OpenCode", &[]),
            entry("NuGet", &[]),
            entry("Geoff", &[]),
            entry("Jeff", &[]),
            entry("Studio", &[]),
            entry("Open", &[]),
        ],
        true,
    );
    for raw in [
        r"地址 https://example.org/github?q=Stacy 地址 Stacy@test.net，C:\tools\github\Stacy.txt",
        "运行 \x60git hub Versal\x60 和 --github=Versal",
        "git_hub _nuget nuget_Test αnuget nugetÉ GitHubTest startupStacy Stacy2 $Stacy",
        "Stacy.method Versal.js @Stacy src/Versal github-v3 --nuget",
        "Versal first. Versal again. 然后结束。Versal？Versal。",
        "I read A Study in Scarlet. Ask Open code. Let's invite Jeff.",
        "问STACY和stacy、VERSAL。",
        "试一下 git\nhub 什么也不做",
    ] {
        assert_eq!(m.apply(raw).0, raw, "{raw}");
    }
}

#[test]
fn han_aliases_work_in_chinese_prose_while_blocking_single_chars_and_stopwords() {
    let m = Matcher::with_sounds(
        &[
            entry("Claude Code", &["克劳德代码"]),
            entry("轻声", &["精神"]),
            entry("扁食", &["扁肉"]),
            entry("不会替换", &["在", "一个"]),
            entry("English中文", &[]),
        ],
        true,
    );
    assert_eq!(
        m.apply("在一个测试里用克劳德代码写入").0,
        "在一个测试里用Claude Code写入"
    );
    assert_eq!(m.apply("我用精神说话测试精神模式").0, "我用轻声说话测试轻声模式");
    assert_eq!(m.apply("去吃扁肉吧，扁肉。").0, "去吃扁食吧，扁食。");
    assert_eq!(
        m.apply("看看English和English中文").0,
        "看看English和English中文"
    );
}

#[test]
fn second_chinese_correction_auto_promotes_and_applies_in_prose() {
    let mut store = LearnedStore::default();
    assert_eq!(note_correction(&mut store, "精神", "轻声", "test", true), (true, None));
    assert!(store.learned.is_empty());
    assert!(!store.suggestions[0].review);
    assert_eq!(
        note_correction(&mut store, "精神", "轻声", "test", true).1.as_deref(),
        Some("轻声")
    );
    let mut state = State { learned: store, ..Default::default() };
    state.rebuild();
    assert_eq!(state.matcher.apply("用精神说一句").0, "用轻声说一句");
}

#[test]
fn review_flags_survive_and_a_different_target_never_auto_promotes() {
    let mut store = LearnedStore::default();
    for (wrong, right) in [
        ("tabless", "Typeless"),
        ("TABLess", "Tablets"),
        ("tabless", "Typeless"),
        ("普通", "名词"),
        ("普通", "名词"),
    ] {
        assert_eq!(
            note_correction(&mut store, wrong, right, "fixture", true),
            (true, None)
        );
    }
    assert!(store.learned.is_empty());
    assert!(store.suggestions.iter().all(|s| s.review));
    let mut restored: LearnedStore =
        serde_json::from_slice(&serde_json::to_vec(&store).unwrap()).unwrap();
    assert_eq!(
        note_correction(&mut restored, "tabless", "Typeless", "fixture", true).1,
        None
    );
    assert_eq!(restored.suggestions[0].count, 3);
}

#[test]
fn manual_alias_edits_do_not_steal_other_terms_or_delete_siblings() {
    let mut state = State::default();
    state.rebuild();
    state.learned = edited_store(&state, "open code", "OpenCode", None).unwrap();
    state.rebuild();
    assert_eq!(state.matcher.apply("运行open code").0, "运行OpenCode");
    state.learned = edited_store(&state, "open coat", "OpenCode", None).unwrap();
    state.rebuild();
    assert!(edited_store(&state, "Open Coat", "NewCode", None).is_err());
    assert!(edited_store(&state, "github", "NewCode", None).is_err());
    assert!(edited_store(&state, "next", "Next.js", None).is_err());
    assert!(edited_store(&state, "在", "再", None).is_err());
    state.learned = edited_store(&state, "open kod", "OpenCode", Some("open coat")).unwrap();
    state.rebuild();
    assert_eq!(
        state.matcher.apply("open coat，open kod").0,
        "open coat，OpenCode"
    );
    assert!(edited_store(&state, "", "OpenCode", Some("open coat")).is_err());
    state.learned = edited_store(&state, "", "OpenCode", Some("open kod")).unwrap();
    assert_eq!(state.learned.learned[0].aliases, ["open code"]);
}

#[test]
fn language_model_probes_respect_technical_and_script_boundaries() {
    assert_eq!(extract_latin_probes("😀type和skript"), ["type", "skript"]);
    assert_eq!(
        extract_latin_probes("type skript"),
        ["type", "typeskript", "skript"]
    );
    assert!(extract_latin_probes(
        "https://example.org/typeless test@sample.org \x60type skript\x60"
    )
    .is_empty());
}

#[test]
fn preferred_spelling_still_beats_the_builtin_seed() {
    let mut state = State {
        base: vec![
            entry("type script", &["TypeScript"]),
            entry("TypeScript", &["type script"]),
        ],
        decisions: Some(Decisions {
            canonical: HashMap::from([("typescript".into(), "type script".into())]),
            ..Default::default()
        }),
        ..Default::default()
    };
    state.rebuild();
    assert_eq!(state.matcher.apply("写 TypeScript").0, "写 type script");
}
