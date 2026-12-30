use super::*;

fn fixture() -> Result<Connection> {
    let mut db = open(Path::new(":memory:"))?;
    insert(
        &mut db,
        Dictation {
            started: 10000,
            ms: 2000,
            mode: "tidy".into(),
            raw: "原始".into(),
            draft: "词典".into(),
            text: "山谷".into(),
            meta_json: r#"{"app_rev":"test","prompt_ver":"tidy-v1","gain_db":12.5}"#.into(),
        },
    )?;
    Ok(db)
}

#[test]
fn stores_text_and_meta_without_local_audio() -> Result<()> {
    let mut db = fixture()?;
    for term in ["原始", "词典", "山谷"] {
        let p = list(&db, "valley", term, 0)?;
        assert_eq!(p.total, 1);
        assert!(p.items[0].meta_json.contains("tidy-v1"));
    }
    assert!(audio_bytes("v-10000").is_err());
    let updated: i64 = db.query_row("SELECT updated FROM entries WHERE id='v-10000'", [], |r| r.get(0))?;
    assert!(updated > 0);
    remove(&mut db, "v-10000")?;
    assert_eq!(list(&db, "valley", "", 0)?.total, 0);
    // 删掉的山谷记录只留空白标记：编号和删除时间，正文不留
    let (gone, at): (String, i64) = db.query_row("SELECT id,updated FROM tombstones", [], |r| Ok((r.get(0)?, r.get(1)?)))?;
    assert_eq!(gone, "v-10000");
    assert!(at >= updated);
    assert_eq!(db.query_row("SELECT count(*) FROM entries", [], |r| r.get::<_, i64>(0))?, 0);
    Ok(())
}

#[test]
fn old_database_gets_sync_columns() -> Result<()> {
    let path = std::env::temp_dir().join(format!("valley-history-old-{}.sqlite3", std::process::id()));
    let _ = std::fs::remove_file(&path);
    {
        let db = Connection::open(&path)?;
        db.execute_batch(
            "CREATE TABLE entries(id TEXT PRIMARY KEY, source TEXT NOT NULL, kind TEXT NOT NULL,
              started INTEGER NOT NULL, ms INTEGER NOT NULL, body TEXT NOT NULL, raw TEXT NOT NULL DEFAULT '',
              draft TEXT NOT NULL DEFAULT '', has_audio INTEGER NOT NULL, approved_id TEXT);
            INSERT INTO entries(id,source,kind,started,ms,body,has_audio) VALUES('v-5000','valley','deep',5000,1500,'旧记录',0);",
        )?;
    }
    let result = (|| -> Result<(i64, String)> {
        let db = open(&path)?;
        Ok(db.query_row("SELECT updated,body FROM entries WHERE id='v-5000'", [], |r| Ok((r.get(0)?, r.get(1)?)))?)
    })();
    for suffix in ["", "-wal", "-shm"] {
        let _ = std::fs::remove_file(format!("{}{suffix}", path.display()));
    }
    assert_eq!(result?, (6500, "旧记录".to_owned()));
    Ok(())
}

#[test]
fn classifies_real_world_attribution_buckets() {
    // 1. ASR 对了但润色改坏（今天实测案例）
    let drift = classify_pair(
        "OK,那你结合以上的两种回答,给我一个破局式的。",
        "OK,那你结合以上的两种回答，给我一个破局式的。",
        "OK，那你结合以上两种回答，给我一个高雅空转计划式的。",
        "OK，那你结合以上的两种回答，给我一个破局式的",
        "",
    );
    assert_eq!(drift.tag, "polish_drift");
    assert!(drift.issue);

    // 2. 护栏拦截退回
    let fb = classify_pair(
        "把页脚去掉好吧我们不需要",
        "把页脚去掉好吧我们不需要",
        "把页脚去掉好吧我们不需要",
        "把页脚去掉，我们不需要。",
        r#"{"guard_reasons":["删多了 32%"]}"#,
    );
    // 高相似度时不算问题；若相似度偏低则归入护栏退回
    assert_eq!(fb.tag, "match");
    let fb_low = classify_pair(
        "把那个什么夜角就是每页最下方那个东西去掉吧好吧我们不需要了然后重复一遍",
        "把那个什么夜角就是每页最下方那个东西去掉吧好吧我们不需要了然后重复一遍",
        "把那个什么夜角就是每页最下方那个东西去掉吧好吧我们不需要了然后重复一遍",
        "把每页最下方的页脚去掉，我们不需要。",
        r#"{"guard_reasons":["删多了 40%"]}"#,
    );
    assert_eq!(fb_low.tag, "guard_fallback");
    assert!(fb_low.issue);
    // 即使退回后原稿相似度 >= 88%，只要被扔掉的模型输出明显更接近参考稿，仍必须如实标成「护栏退回」
    let fb_better_model = classify_pair(
        "且我们这个是不用那个就不用网络的话，那我们这个岂不是优势很大？你觉得我应该就是现在就开始把影子输入法关掉吗？",
        "且我们这个是不用那个就不用网络的话，那我们这个岂不是优势很大？你觉得我应该就是现在就开始把影子输入法关掉吗？",
        "且我们这个是不用那个就不用网络的话，那我们这个岂不是优势很大？你觉得我应该就是现在就开始把影子输入法关掉吗？",
        "且我们这个是不用网络的话，那我们岂不是优势很大？你觉得我应该现在就把影子输入法关掉吗？",
        r#"{"guard_reasons":["否定次数 3→2"],"polish_chunks":[{"used_fallback":true,"model_out":"且我们这个是不用网络的话，那我们这岂不是优势很大？你觉得我应该现在就把影子输入法关掉吗？","final_text":"且我们这个是不用那个就不用网络的话，那我们这个岂不是优势很大？你觉得我应该就是现在就开始把影子输入法关掉吗？"}]}"#,
    );
    assert_eq!(fb_better_model.tag, "guard_fallback");
    assert!(fb_better_model.issue);

    // 3. 仅风格压缩差异（Typeless 精简了口水词，但核心词全在山谷稿里）
    let style = classify_pair(
        "然后一和二都是这样，一和二都是这样，按照我相同的那个按照相同的来写，好吧。",
        "然后一和二都是这样，一和二都是这样，按照我相同的那个按照相同的来写，好吧。",
        "然后一和二都是这样，一和二都是这样，按照我相同的那个按照相同的来写，好吧。",
        "一和二都是这样，按照相同的来写，好吧",
        "",
    );
    assert_eq!(style.tag, "style_diff");
    assert!(!style.issue);

    // 4. ASR 识别差异（专名听错）
    let asr = classify_pair(
        "帮我给这个山谷文类变成一个历史记录，就跟TypeScript一样",
        "帮我给这个山谷文类变成一个历史记录，就跟TypeScript一样",
        "帮我给这个山谷文类变成一个历史记录，就跟TypeScript一样",
        "帮我们这个山谷Valley配上一个历史记录界面，就像Typeless一样",
        "",
    );
    assert_eq!(asr.tag, "asr_gap");
    assert!(asr.issue);
}

#[test]
fn rejects_ambiguous_pairs_and_builds_agent_brief() -> Result<()> {
    let mut db = fixture()?;
    let put = "INSERT INTO entries(id,source,kind,started,ms,body,has_audio) VALUES(?1,'typeless',?2,?3,?4,'完全不同的参考稿',0)";
    db.execute(put, params!["a", "voice_transcript", 10200, 2090])?;
    db.execute(put, params!["b", "voice_translation", 10200, 2090])?;
    db.execute(put, params!["c", "voice_transcript", 10200, 6000])?;
    db.execute(put, params!["d", "voice_transcript", 13300, 2000])?;
    let page = list(&db, "pairs", "", 0)?;
    assert_eq!(page.total, 1);
    assert_eq!(page.summary.total_pairs, 1);
    assert_eq!(page.summary.asr_gap, 1);
    assert_eq!(list(&db, "issues", "", 0)?.total, 1);
    let brief = agent_brief(&db, 10)?;
    assert!(brief.contains("山谷 Valley · 双录诊断摘要"));
    assert!(brief.contains("识别差异"));
    assert!(brief.contains("tidy-v1"));
    db.execute(put, params!["e", "voice_transcript", 10700, 2100])?;
    assert_eq!(list(&db, "pairs", "", 0)?.total, 0);
    remove(&mut db, "e")?;
    db.execute(
        "INSERT INTO entries(id,source,kind,started,ms,body,has_audio) VALUES('f','valley','tidy',10300,2000,'谷',0)",
        [],
    )?;
    assert_eq!(list(&db, "pairs", "", 0)?.total, 0);
    Ok(())
}

#[test]
fn long_takes_pair_despite_seconds_of_hotkey_offset() -> Result<()> {
    // 2026-12-15 实测：89.4 秒的一段，Typeless 晚 2.9 秒开始、2.5 秒结束，旧的固定 2.5 秒容差配不上。
    let db = open(Path::new(":memory:"))?;
    db.execute("INSERT INTO entries(id,source,kind,started,ms,body,has_audio) VALUES('v','valley','tidy',1000000,89400,'山谷',0)", [])?;
    db.execute("INSERT INTO entries(id,source,kind,started,ms,body,has_audio) VALUES('t','typeless','voice_transcript',1002891,89008,'参考',0)", [])?;
    assert_eq!(list(&db, "pairs", "", 0)?.total, 1);
    Ok(())
}

#[test]
fn import_reads_metadata_only_and_serves_audio_from_recordings_dir() -> Result<()> {
    let root = std::env::temp_dir().join(format!(
        "valley-test-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_nanos()
    ));
    std::fs::create_dir_all(root.join("Recordings"))?;
    let src_path = root.join("typeless.db");
    let src = Connection::open(&src_path)?;
    let id = "12345678-1234-1234-1234-123456789abc";
    let mut ogg = vec![0u8; 64];
    ogg[0..4].copy_from_slice(b"OggS");
    ogg[5] = 4; // EOS flag
    ogg[28..36].copy_from_slice(b"OpusHead");
    std::fs::write(root.join("Recordings").join(format!("{id}.ogg")), &ogg)?;

    src.execute_batch("CREATE TABLE history_v2(id,user_id,mode,refined_text,duration,created_at,audio_local_path,status);
        INSERT INTO history_v2 VALUES('12345678-1234-1234-1234-123456789abc','me','voice_transcript','词',1.9,'1970-01-01T00:00:10.111Z','local.ogg','completed');
        INSERT INTO history_v2 VALUES('../oops','me','voice_transcript','词',1.9,'1970-01-01T00:00:10.111Z','../oops','completed');")?;
    let mut db = fixture()?;
    assert_eq!(typeless::import(&mut db, &root, true)?, 1);
    assert_eq!(typeless::import(&mut db, &root, false)?, 0);
    let imported = list(&db, "typeless", "词", 0)?;
    assert_eq!(imported.total, 1);
    assert_eq!(imported.items[0].source, "typeless");
    assert!(imported.items[0].other_audio);
    assert!(imported.items[0].reference.is_none());
    let page = list(&db, "pairs", "", 0)?;
    assert_eq!(page.total, 1);
    assert!(page.items[0].other_audio);
    assert_eq!(typeless::read_recording_from(&root, id)?, ogg);
    assert!(typeless::read_recording_from(&root, "../oops").is_err());

    src.execute("UPDATE history_v2 SET refined_text='改' WHERE id=?1", [id])?;
    assert_eq!(typeless::import(&mut db, &root, false)?, 1);
    remove(&mut db, id)?;
    assert_eq!(typeless::import(&mut db, &root, true)?, 0);
    src.execute("UPDATE history_v2 SET user_id='unknown'", [])?;
    assert!(typeless::import(&mut db, &root, true).is_err());
    drop(src);
    std::fs::remove_dir_all(root)?;
    Ok(())
}

#[test]
fn insights_sum_deep_usage_per_local_day() -> Result<()> {
    let mut db = fixture()?;
    let usage = r#"{"deep_usage":{"model":"deepseek-flash","prompt":900,"hit":600,"miss":300,"completion":100,"cost_yuan":0.0007,"peak":false}}"#;
    for (started, meta) in [(20_000, usage), (30_000, usage), (40_000, r#"{"deep_usage":null}"#)] {
        insert(&mut db, Dictation {
            started, ms: 1000, mode: "deep".into(), raw: String::new(), draft: String::new(),
            text: "你好世界".into(), meta_json: meta.into(),
        })?;
    }
    let days = insights(&db)?;
    assert_eq!(days.len(), 1);
    let d = &days[0];
    assert_eq!((d.count, d.chars, d.ms, d.api_calls), (4, 14, 5000, 2));
    assert_eq!((d.prompt, d.hit, d.completion), (1800, 1200, 200));
    assert!((d.cost - 0.0014).abs() < 1e-12);
    Ok(())
}

#[test]
fn latency_insights_and_typeless_meta_compare_fairly() -> Result<()> {
    let root = std::env::temp_dir().join(format!(
        "valley-lat-{}-{}",
        std::process::id(),
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)?.as_nanos()
    ));
    std::fs::create_dir_all(&root)?;
    let src_path = root.join("typeless.db");
    let src = Connection::open(&src_path)?;
    // 3 条不同时长：短句(4s，处理 1.8s)、中段(20s，处理 3.2s)、长段(40s，处理 7.5s)，外加 1 条云端事后改写时间戳（应忽略 proc_ms）
    src.execute_batch(
        "CREATE TABLE history_v2(id,user_id,mode,refined_text,duration,created_at,updated_at,app_version,audio_local_path,status);
        INSERT INTO history_v2 VALUES('11111111-1111-1111-1111-111111111111','me','voice_transcript','短句',4.0,'2026-12-23T02:00:00.000Z','2026-12-23T02:00:05.800Z','win_2.17.0','','completed');
        INSERT INTO history_v2 VALUES('22222222-2222-2222-2222-222222222222','me','voice_transcript','中段',20.0,'2026-12-23T02:01:00.000Z','2026-12-23T02:01:23.200Z','win_2.17.0','','completed');
        INSERT INTO history_v2 VALUES('33333333-3333-3333-3333-333333333333','me','voice_transcript','长段',40.0,'2026-12-23T02:02:00.000Z','2026-12-23T02:02:47.500Z','win_2.17.0','','completed');
        INSERT INTO history_v2 VALUES('44444444-4444-4444-4444-444444444444','me','voice_transcript','异常',5.0,'2026-12-23T02:03:00.000Z','2026-12-23T03:03:00.000Z','win_2.17.0','','completed');",
    )?;

    let mut db = open(Path::new(":memory:"))?;
    assert_eq!(typeless::import(&mut db, &root, true)?, 4);
    let base_ms: i64 = 1_797_991_200_000; // 2026-12-23T02:00:00Z
    // 先测试 Typeless 比山谷先到：attach_typeless_paste_ms 暂存，insert 时自动合并进 meta_json
    assert!(!attach_typeless_paste_ms(&mut db, base_ms, 950)?);
    insert(&mut db, Dictation {
        started: base_ms, ms: 4000, mode: "deep".into(), raw: "短句".into(), draft: "短句".into(), text: "短句".into(),
        meta_json: r#"{"total_ms":1100,"asr_ms":300,"polish_ms":700}"#.into(),
    })?;
    // 中段：山谷快（1.5s vs DB 3.2s）
    insert(&mut db, Dictation {
        started: base_ms + 60_000, ms: 20_000, mode: "deep".into(), raw: "中段".into(), draft: "中段".into(), text: "中段".into(),
        meta_json: r#"{"total_ms":1500,"asr_ms":500,"polish_ms":900}"#.into(),
    })?;
    // 长段：山谷先写完，后到达实测粘贴 7.9s
    insert(&mut db, Dictation {
        started: base_ms + 120_000, ms: 40_000, mode: "deep".into(), raw: "长段".into(), draft: "长段".into(), text: "长段".into(),
        meta_json: r#"{"total_ms":2400,"asr_ms":800,"polish_ms":1500}"#.into(),
    })?;
    assert!(attach_typeless_paste_ms(&mut db, base_ms + 120_000, 7900)?);

    let page = list(&db, "pairs", "", 0)?;
    assert_eq!(page.total, 3);
    assert!(page.items[0].other_meta_json.contains("win_2.17.0"));
    assert!(page.items[0].meta_json.contains("7900"));

    let lat = latency_insights(&db)?;
    assert_eq!(lat.paired.count, 3);
    assert_eq!(lat.paired.exact_count, 2);
    assert_eq!(lat.paired.valley_med_ms, Some(1500));
    assert_eq!(lat.paired.typeless_med_ms, Some(3200));
    assert_eq!(lat.paired.valley_wins, 2);
    assert_eq!(lat.paired.typeless_wins, 1);
    assert_eq!(lat.paired.ties, 0);
    assert_eq!(lat.paired.buckets[0].typeless_med_ms, Some(950));
    assert_eq!(lat.paired.buckets[1].typeless_med_ms, Some(3200));
    assert_eq!(lat.paired.buckets[2].typeless_med_ms, Some(7900));
    assert_eq!(lat.days.len(), 1);
    assert_eq!((lat.days[0].paired_valley_wins, lat.days[0].paired_ties, lat.days[0].paired_typeless_wins), (2, 0, 1));
    assert_eq!(lat.days[0].typeless_count, 3); // 第 4 条 1 小时的异常 proc_ms 被过滤
    assert_eq!(lat.days[0].typeless_version.as_deref(), Some("win_2.17.0"));

    drop(src);
    std::fs::remove_dir_all(root)?;
    Ok(())
}
