//! 安卓端的 JNI 入口，对应 Kotlin 的 `Core`。

#[cfg(target_os = "android")]
mod asr;
pub mod dictation;
pub mod store_bridge;

#[cfg(target_os = "android")]
mod bridge {
    use std::path::Path;
    use std::sync::mpsc::{self, Sender};
    use std::sync::{Mutex, OnceLock};

    use jni::objects::{JClass, JShortArray, JString};
    use jni::sys::{jint, jlong, jstring};
    use jni::JNIEnv;
    use valley_text::dict::{Dict, WordState};

    use crate::asr::Asr;
    use crate::dictation::{worker, Dictation, Finish, Job};
    use crate::store_bridge::{self, StoreHandle};

    static JOBS: OnceLock<Mutex<Sender<Job>>> = OnceLock::new();
    static DICT: Mutex<Option<Dict>> = Mutex::new(None);
    static CURRENT: Mutex<Option<Dictation>> = Mutex::new(None);
    static STORE: Mutex<Option<StoreHandle>> = Mutex::new(None);

    fn jobs() -> Sender<Job> {
        JOBS.get_or_init(|| {
            let (tx, rx) = mpsc::channel();
            std::thread::Builder::new()
                .name("valley-asr".into())
                .spawn(move || worker(rx, Asr::open, |a, pcm| a.transcribe(pcm)))
                .expect("识别线程");
            Mutex::new(tx)
        })
        .lock()
        .unwrap()
        .clone()
    }

    fn string(env: &mut JNIEnv, s: &JString) -> String {
        env.get_string(s).map(Into::into).unwrap_or_default()
    }

    fn reply(env: &JNIEnv, value: serde_json::Value) -> jstring {
        env.new_string(value.to_string()).map(|s| s.into_raw()).unwrap_or(std::ptr::null_mut())
    }

    fn reply_res<T: serde::Serialize>(env: &JNIEnv, res: Result<T, String>) -> jstring {
        reply(
            env,
            match res {
                Ok(v) => serde_json::to_value(v).unwrap_or_default(),
                Err(e) => serde_json::json!({ "error": e }),
            },
        )
    }

    fn with_store<T>(f: impl FnOnce(&mut StoreHandle) -> Result<T, String>) -> Result<T, String> {
        let mut guard = STORE.lock().unwrap();
        let store = guard.as_mut().ok_or_else(|| "数据目录尚未初始化".to_string())?;
        f(store)
    }

    fn sync_dict_from_store() {
        if let Some(store) = STORE.lock().unwrap().as_ref() {
            *DICT.lock().unwrap() = Some(Dict::from_words(&store.words));
        }
    }

    /// 初始化跨端共享存储：迁移旧词典到 `words.json`、打开 `history.sqlite3`、加载词典匹配器。
    /// 返回空串表示正常，非空为错误提示。
    #[no_mangle]
    extern "system" fn Java_local_valley_voice_Core_initStore(
        mut env: JNIEnv,
        _: JClass,
        data_dir: JString,
        legacy_dict_dir: JString,
        owner: JString,
        device: JString,
    ) -> jstring {
        let data_dir = string(&mut env, &data_dir);
        let legacy_dict_dir = string(&mut env, &legacy_dict_dir);
        let owner = string(&mut env, &owner);
        let device = string(&mut env, &device);
        let err = match StoreHandle::open(
            Path::new(&data_dir),
            Path::new(&legacy_dict_dir),
            owner,
            device,
        ) {
            Ok((handle, dict)) => {
                *DICT.lock().unwrap() = Some(dict);
                *STORE.lock().unwrap() = Some(handle);
                String::new()
            }
            Err(e) => {
                *DICT.lock().unwrap() = Some(Dict::build(&[], &Default::default(), &valley_text::dict::Vocab::builtin()));
                e
            }
        };
        env.new_string(err).map(|s| s.into_raw()).unwrap_or(std::ptr::null_mut())
    }

    /// 阻塞到模型装好。返回 `{"ms":…}` 或 `{"error":…}`。
    #[no_mangle]
    extern "system" fn Java_local_valley_voice_Core_load(mut env: JNIEnv, _: JClass, model: JString) -> jstring {
        let (tx, rx) = mpsc::channel();
        let _ = jobs().send(Job::Load(string(&mut env, &model), tx));
        let out = rx.recv().unwrap_or_else(|_| Err("识别线程已退出".into()));
        reply(&env, match out {
            Ok(ms) => serde_json::json!({ "ms": ms }),
            Err(e) => serde_json::json!({ "error": e }),
        })
    }

    #[no_mangle]
    extern "system" fn Java_local_valley_voice_Core_unload(_: JNIEnv, _: JClass) {
        let _ = jobs().send(Job::Unload);
    }

    /// 兼容旧调用：读词典目录，优先 `words.json`。返回错误信息或空串。
    #[no_mangle]
    extern "system" fn Java_local_valley_voice_Core_loadDict(mut env: JNIEnv, _: JClass, dir: JString) -> jstring {
        let dir = string(&mut env, &dir);
        let (dict, error) = match Dict::load(Path::new(&dir)) {
            Ok(d) => (d, String::new()),
            Err(e) => (Dict::build(&[], &Default::default(), &valley_text::dict::Vocab::builtin()), e),
        };
        *DICT.lock().unwrap() = Some(dict);
        env.new_string(error).map(|s| s.into_raw()).unwrap_or(std::ptr::null_mut())
    }

    #[no_mangle]
    extern "system" fn Java_local_valley_voice_Core_start(_: JNIEnv, _: JClass) {
        *CURRENT.lock().unwrap() = Some(Dictation::new(jobs()));
    }

    #[no_mangle]
    extern "system" fn Java_local_valley_voice_Core_push(env: JNIEnv, _: JClass, samples: JShortArray, n: jint) {
        let mut buf = vec![0i16; n.max(0) as usize];
        if env.get_short_array_region(&samples, 0, &mut buf).is_ok() {
            if let Some(d) = CURRENT.lock().unwrap().as_mut() {
                d.push(&buf);
            }
        }
    }

    #[no_mangle]
    extern "system" fn Java_local_valley_voice_Core_pushScreen(
        mut env: JNIEnv,
        _: JClass,
        title: JString,
        before: JString,
        after: JString,
        visible: JString,
        ms: jint,
    ) {
        let snap = valley_text::screen::ScreenText {
            title: string(&mut env, &title),
            before: string(&mut env, &before),
            after: string(&mut env, &after),
            visible: string(&mut env, &visible),
        };
        if let Some(d) = CURRENT.lock().unwrap().as_mut() {
            d.push_screen(snap, ms.max(0) as u32);
        }
    }

    #[no_mangle]
    extern "system" fn Java_local_valley_voice_Core_probeScreen(
        mut env: JNIEnv,
        _: JClass,
        title: JString,
        before: JString,
        after: JString,
        visible: JString,
    ) -> jstring {
        let snap = valley_text::screen::ScreenText {
            title: string(&mut env, &title),
            before: string(&mut env, &before),
            after: string(&mut env, &after),
            visible: string(&mut env, &visible),
        };
        let raw_chars = snap.title.chars().count()
            + snap.before.chars().count()
            + snap.after.chars().count()
            + snap.visible.chars().count();
        let deep = valley_text::screen::deep_text(&snap, "");
        reply(&env, serde_json::json!({
            "raw_chars": raw_chars,
            "deep_chars": deep.chars().count(),
            "title_chars": snap.title.chars().count(),
            "before_chars": snap.before.chars().count(),
            "after_chars": snap.after.chars().count(),
            "visible_chars": snap.visible.chars().count(),
        }))
    }

    #[no_mangle]
    extern "system" fn Java_local_valley_voice_Core_cancel(_: JNIEnv, _: JClass) {
        CURRENT.lock().unwrap().take();
    }

    /// 阻塞到出结果。`how` 见 [`Finish`]，返回 [`crate::dictation::Outcome`] 或 `{"error":…}`。
    #[no_mangle]
    extern "system" fn Java_local_valley_voice_Core_finish(mut env: JNIEnv, _: JClass, how: JString) -> jstring {
        let how: Finish = serde_json::from_str(&string(&mut env, &how)).unwrap_or_default();
        let current = CURRENT.lock().unwrap().take();
        let out = match current {
            Some(d) => d.finish(DICT.lock().unwrap().get_or_insert_with(Dict::default), &how),
            None => Err("没有在录音".into()),
        };
        reply_res(&env, out)
    }

    // ------------------------------------------------------------------ 历史库 JNI

    #[no_mangle]
    extern "system" fn Java_local_valley_voice_Core_migrateNotes(mut env: JNIEnv, _: JClass, notes_json: JString) -> jstring {
        let raw = string(&mut env, &notes_json);
        let res = with_store(|s| s.migrate_notes_json(&raw)).map(|moved| serde_json::json!({ "moved": moved }));
        reply_res(&env, res)
    }

    #[no_mangle]
    extern "system" fn Java_local_valley_voice_Core_saveHistory(
        mut env: JNIEnv,
        _: JClass,
        started: jlong,
        ms: jlong,
        kind: JString,
        raw: JString,
        draft: JString,
        body: JString,
        meta_json: JString,
    ) -> jstring {
        let kind = string(&mut env, &kind);
        let raw = string(&mut env, &raw);
        let draft = string(&mut env, &draft);
        let body = string(&mut env, &body);
        let meta_json = string(&mut env, &meta_json);
        let res = with_store(|s| s.save_phone_entry(started, ms, kind, raw, draft, body, meta_json))
            .map(|id| serde_json::json!({ "id": id }));
        reply_res(&env, res)
    }

    #[no_mangle]
    extern "system" fn Java_local_valley_voice_Core_listHistory(
        mut env: JNIEnv,
        _: JClass,
        scope: JString,
        query: JString,
        offset: jint,
        limit: jint,
    ) -> jstring {
        let scope = string(&mut env, &scope);
        let query = string(&mut env, &query);
        let res = with_store(|s| s.list_history(&scope, &query, offset.max(0) as usize, limit.max(1) as usize));
        reply_res(&env, res)
    }

    #[no_mangle]
    extern "system" fn Java_local_valley_voice_Core_deleteHistory(mut env: JNIEnv, _: JClass, id: JString) -> jstring {
        let id = string(&mut env, &id);
        let res = with_store(|s| s.delete_history(&id)).map(|ok| serde_json::json!({ "deleted": ok }));
        reply_res(&env, res)
    }

    #[no_mangle]
    extern "system" fn Java_local_valley_voice_Core_insightsSummary(mut env: JNIEnv, _: JClass, scope: JString) -> jstring {
        let scope = string(&mut env, &scope);
        let res = with_store(|s| s.insights_summary(&scope));
        reply_res(&env, res)
    }

    // ------------------------------------------------------------------ 统一词典 JNI

    #[no_mangle]
    extern "system" fn Java_local_valley_voice_Core_getWords(env: JNIEnv, _: JClass) -> jstring {
        let res = with_store(|s| Ok(s.words.clone()));
        reply_res(&env, res)
    }

    #[no_mangle]
    extern "system" fn Java_local_valley_voice_Core_saveWord(
        mut env: JNIEnv,
        _: JClass,
        canonical: JString,
        aliases_json: JString,
        state: JString,
        prev_id: JString,
    ) -> jstring {
        let canonical = string(&mut env, &canonical);
        let aliases: Vec<String> = serde_json::from_str(&string(&mut env, &aliases_json)).unwrap_or_default();
        let state = store_bridge::parse_state(&string(&mut env, &state));
        let prev = string(&mut env, &prev_id);
        let prev_opt = (!prev.trim().is_empty()).then_some(prev.as_str());
        let res = with_store(|s| s.save_word(&canonical, aliases, state, prev_opt));
        if res.is_ok() {
            sync_dict_from_store();
        }
        reply_res(&env, res)
    }

    #[no_mangle]
    extern "system" fn Java_local_valley_voice_Core_setWordState(
        mut env: JNIEnv,
        _: JClass,
        id: JString,
        state: JString,
    ) -> jstring {
        let id = string(&mut env, &id);
        let state: WordState = store_bridge::parse_state(&string(&mut env, &state));
        let res = with_store(|s| s.set_word_state(&id, state));
        if res.is_ok() {
            sync_dict_from_store();
        }
        reply_res(&env, res)
    }

    #[no_mangle]
    extern "system" fn Java_local_valley_voice_Core_deleteWord(mut env: JNIEnv, _: JClass, id: JString) -> jstring {
        let id = string(&mut env, &id);
        let res = with_store(|s| s.delete_word(&id));
        if res.is_ok() {
            sync_dict_from_store();
        }
        reply_res(&env, res)
    }

    #[no_mangle]
    extern "system" fn Java_local_valley_voice_Core_acceptSuggestion(
        mut env: JNIEnv,
        _: JClass,
        wrong: JString,
        right: JString,
    ) -> jstring {
        let wrong = string(&mut env, &wrong);
        let right = string(&mut env, &right);
        let res = with_store(|s| s.accept_suggestion(&wrong, &right));
        if res.is_ok() {
            sync_dict_from_store();
        }
        reply_res(&env, res)
    }

    #[no_mangle]
    extern "system" fn Java_local_valley_voice_Core_dismissSuggestion(
        mut env: JNIEnv,
        _: JClass,
        wrong: JString,
        right: JString,
    ) -> jstring {
        let wrong = string(&mut env, &wrong);
        let right = string(&mut env, &right);
        let res = with_store(|s| s.dismiss_suggestion(&wrong, &right));
        if res.is_ok() {
            sync_dict_from_store();
        }
        reply_res(&env, res)
    }

    #[no_mangle]
    extern "system" fn Java_local_valley_voice_Core_undoCorrection(
        mut env: JNIEnv,
        _: JClass,
        wrong: JString,
        right: JString,
    ) -> jstring {
        let wrong = string(&mut env, &wrong);
        let right = string(&mut env, &right);
        let res = with_store(|s| s.undo_correction(&wrong, &right));
        if res.is_ok() {
            sync_dict_from_store();
        }
        reply_res(&env, res)
    }

    #[no_mangle]
    extern "system" fn Java_local_valley_voice_Core_saveContextGroup(
        mut env: JNIEnv,
        _: JClass,
        id: JString,
        triggers_json: JString,
        terms_json: JString,
    ) -> jstring {
        let id = string(&mut env, &id);
        let id_opt = (!id.trim().is_empty()).then_some(id.as_str());
        let triggers: Vec<String> = serde_json::from_str(&string(&mut env, &triggers_json)).unwrap_or_default();
        let terms: Vec<String> = serde_json::from_str(&string(&mut env, &terms_json)).unwrap_or_default();
        let res = with_store(|s| s.save_context_group(id_opt, triggers, terms));
        if res.is_ok() {
            sync_dict_from_store();
        }
        reply_res(&env, res)
    }

    #[no_mangle]
    extern "system" fn Java_local_valley_voice_Core_deleteContextGroup(mut env: JNIEnv, _: JClass, id: JString) -> jstring {
        let id = string(&mut env, &id);
        let res = with_store(|s| s.delete_context_group(&id));
        if res.is_ok() {
            sync_dict_from_store();
        }
        reply_res(&env, res)
    }

    // ------------------------------------------------------------------ 云同步 JNI

    #[no_mangle]
    extern "system" fn Java_local_valley_voice_Core_syncNow(
        mut env: JNIEnv,
        _: JClass,
        endpoint: JString,
        token: JString,
    ) -> jstring {
        let endpoint = string(&mut env, &endpoint);
        let token = string(&mut env, &token);
        // 先取路径和身份立刻释放 STORE 锁，绝不让网络请求阻塞录音落库和页面读写。
        let info = with_store(|s| Ok((s.data_dir.clone(), s.owner.clone(), s.device.clone())));
        let res = match info {
            Ok((data_dir, owner, device)) => {
                let cfg = valley_store::sync::SyncConfig {
                    endpoint: if endpoint.trim().is_empty() {
                        valley_store::sync::DEFAULT_ENDPOINT.to_string()
                    } else {
                        endpoint.trim().to_string()
                    },
                    token: token.trim().to_string(),
                    owner_id: owner,
                    device_id: device.clone(),
                };
                let r = valley_store::sync::sync_http(&data_dir, &cfg);
                if let Ok(ref rep) = r {
                    if rep.words_changed {
                        let _ = with_store(|s| s.reload_words_from_disk());
                        sync_dict_from_store();
                    }
                }
                r
            }
            Err(e) => Err(e),
        };
        reply_res(&env, res)
    }

    #[no_mangle]
    extern "system" fn Java_local_valley_voice_Core_syncState(env: JNIEnv, _: JClass) -> jstring {
        let res = with_store(|s| s.sync_state());
        reply_res(&env, res)
    }

    // ------------------------------------------------------------------ 改词自动学词 JNI（共用 valley_text::learn）

    #[no_mangle]
    extern "system" fn Java_local_valley_voice_Core_learnExtract(
        mut env: JNIEnv,
        _: JClass,
        pasted: JString,
        prefix: JString,
        suffix: JString,
        after: JString,
    ) -> jstring {
        let pasted = valley_text::learn::norm_nl(&string(&mut env, &pasted));
        let prefix = valley_text::learn::norm_nl(&string(&mut env, &prefix));
        let suffix = valley_text::learn::norm_nl(&string(&mut env, &suffix));
        let after = valley_text::learn::norm_nl(&string(&mut env, &after));
        let val = match valley_text::learn::corrections_why(&pasted, &prefix, &suffix, &after) {
            Ok(edits) => serde_json::json!({ "edits": edits, "why": "" }),
            Err(why) => serde_json::json!({ "edits": [], "why": why }),
        };
        reply(&env, val)
    }

    #[no_mangle]
    extern "system" fn Java_local_valley_voice_Core_recordCorrection(
        mut env: JNIEnv,
        _: JClass,
        wrong: JString,
        right: JString,
        app: JString,
        auto: jni::sys::jboolean,
    ) -> jstring {
        let wrong = string(&mut env, &wrong);
        let right = string(&mut env, &right);
        let app = string(&mut env, &app);
        let is_auto = auto != 0;
        let res = with_store(|s| s.record_correction(&wrong, &right, &app, is_auto));
        if let Ok((true, _)) = res {
            sync_dict_from_store();
        }
        let val = res.map(|(saved, word)| serde_json::json!({ "saved": saved, "word": word }));
        reply_res(&env, val)
    }
}
