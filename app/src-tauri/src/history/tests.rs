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
fn attributes_paired_text_without_declaring_a_winner() {
    let same = "周五在会议室讨论预算";
    let changed = "请到车站领取资料";
    assert_eq!(classify_pair(same, same, same, same, "").tag, "match");
    assert_eq!(classify_pair(same, same, changed, same, "").tag, "polish_drift");
    assert_eq!(classify_pair(same, same, same, changed, "").tag, "asr_gap");
    assert_eq!(classify_pair(same, same, same, changed, r#"{"guard_reasons":["length"]}"#).tag, "guard_fallback");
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
