//! 安卓端的 JNI 入口，对应 Kotlin 的 `Core`。

#[cfg(target_os = "android")]
mod asr;
pub mod cpu;
pub mod dictation;
pub mod clips;
pub mod store_bridge;

#[cfg(target_os = "android")]
mod bridge {
    use std::path::Path;
    use std::sync::atomic::{AtomicBool, AtomicU64, AtomicU8, Ordering};
    use std::sync::mpsc::{self, Sender};
    use std::sync::{Arc, Mutex, OnceLock};

    use jni::objects::{GlobalRef, JClass, JObject, JShortArray, JString, JValue};
    use jni::sys::{jboolean, jint, jlong, jstring};
    use jni::{JNIEnv, JavaVM};
    use valley_store::words::{UndoStatus, UndoWordOp};
    use valley_text::cloud_asr::CloudAsr;
    use valley_text::dict::{Dict, WordState};
    use valley_text::speech::Decoded;

    use crate::asr::{self, Asr};
    use crate::dictation::{worker, Dictation, Finish, Job};
    use crate::store_bridge::{self, StoreHandle};

    static JOBS: OnceLock<Mutex<Sender<Job>>> = OnceLock::new();
    static DICT: Mutex<Option<Arc<Dict>>> = Mutex::new(None);
    static LAST_FAILED:Mutex<Option<(std::time::Instant,Dictation)>>=Mutex::new(None);
    static EPOCH:AtomicU64=AtomicU64::new(0);
    static SESSION:AtomicU64=AtomicU64::new(0);

    fn clear_failed(){
        let mut slot=LAST_FAILED.lock().unwrap();
        EPOCH.fetch_add(1,Ordering::SeqCst);
        *slot=None;
    }

    #[no_mangle]
    extern "system" fn Java_local_valley_voice_Core_clearFailed(_:JNIEnv,_:JClass){clear_failed()}

    static CURRENT: Mutex<Option<Dictation>> = Mutex::new(None);
    static PREFETCH_STOP: Mutex<Option<Arc<AtomicBool>>> = Mutex::new(None);
    static STORE: Mutex<Option<StoreHandle>> = Mutex::new(None);

    fn stop_idle_prefetch() {
        if let Some(flag) = PREFETCH_STOP.lock().unwrap().take() {
            flag.store(true, Ordering::Release);
        }
    }
    /// 0 = 未装载, 1 = 装载中, 2 = 已就绪
    static MODEL_STATE: AtomicU8 = AtomicU8::new(0);
    static LAST_LOAD_MS: AtomicU64 = AtomicU64::new(0);
    /// 本次口述是否走局域网电脑显卡识别（由开始录音时的 180ms 探活结果设置）。
    static LAN_ASR: AtomicBool = AtomicBool::new(false);
    static JAVA_VM: OnceLock<JavaVM> = OnceLock::new();
    /// 在 Java 线程的 JNI 入口里缓存的 LanAsr 全局类引用；原生线程直接 FindClass 找不到应用类。
    static LAN_CLASS: OnceLock<GlobalRef> = OnceLock::new();

    fn cache_jvm(env: &mut JNIEnv) {
        if let Ok(vm) = env.get_java_vm() {
            let _ = JAVA_VM.set(vm);
        }
        if LAN_CLASS.get().is_none() {
            match env.find_class("local/valley/voice/LanAsr") {
                Ok(cls) => {
                    if let Ok(g) = env.new_global_ref(cls) {
                        let _ = LAN_CLASS.set(g);
                    }
                }
                Err(_) => {
                    // FindClass 失败会挂起 Java 异常；这里必须清掉，绝不能让异常回传到 Java 调用方。
                    let _ = env.exception_clear();
                }
            }
        }
    }
    /// Top-30 词表偏置（只取 active 专名的 canonical），随词典同步刷新。
    static VOCAB: Mutex<Vec<String>> = Mutex::new(Vec::new());

    /// 从识别线程回调 Kotlin 的 LanAsr.recognize(samples, live)，走固定证书 TLS 1.3 发一段 PCM。
    fn lan_recognize(pcm: &[f32], live: bool) -> Result<crate::dictation::RemotePiece, String> {
        let vm = JAVA_VM.get().ok_or_else(|| "JVM 未初始化".to_string())?;
        let class_ref = LAN_CLASS.get().ok_or_else(|| "LanAsr 类未缓存".to_string())?;
        let mut env = vm.attach_current_thread().map_err(|e| e.to_string())?;
        let shorts: Vec<i16> = pcm.iter().map(|&s| (s.clamp(-1.0, 1.0) * 32767.0) as i16).collect();
        let arr = env.new_short_array(shorts.len() as i32).map_err(|e| e.to_string())?;
        env.set_short_array_region(&arr, 0, &shorts).map_err(|e| e.to_string())?;
        let obj: JObject = arr.into();
        let class = unsafe { JClass::from_raw(class_ref.as_obj().as_raw()) };
        let res = match env.call_static_method(
            class,
            "recognize",
            "([SZ)Ljava/lang/String;",
            &[JValue::Object(&obj), JValue::Bool(live as u8)],
        ) {
            Ok(r) => r,
            Err(e) => {
                let _ = env.exception_clear();
                return Err(e.to_string());
            }
        };
        let val = match res.l() {
            Ok(v) => v,
            Err(e) => {
                let _ = env.exception_clear();
                return Err(e.to_string());
            }
        };
        if val.is_null() {
            return Err("电脑识别无返回".into());
        }
        let json: String = env
            .get_string(&JString::from(val))
            .map_err(|e| e.to_string())?
            .into();
        let v: serde_json::Value = serde_json::from_str(&json).map_err(|e| e.to_string())?;
        if v.get("ok").and_then(|x| x.as_bool()).unwrap_or(false) {
            Ok(crate::dictation::RemotePiece {
                backend: "lan_pc",
                text: v.get("text").and_then(|x| x.as_str()).unwrap_or("").to_string(),
                ms: v.get("ms").and_then(|x| x.as_u64()).unwrap_or(0),
                gain_db: v.get("gain_db").and_then(|x| x.as_f64()).unwrap_or(0.0) as f32,
                empty: v.get("empty").and_then(|x| x.as_bool()).unwrap_or(false),
            })
        } else {
            Err(v.get("reason").and_then(|x| x.as_str()).unwrap_or("电脑识别失败").to_string())
        }
    }

    /// 这次口述的云端识别设置，开始录音时由 Kotlin 给。
    static CLOUD: Mutex<Option<CloudAsr>> = Mutex::new(None);

    fn cloud() -> CloudAsr {
        let mut c = CLOUD.lock().unwrap().clone().unwrap_or_default();
        c.vocab = VOCAB.lock().map(|v| v.clone()).unwrap_or_default();
        c
    }

    fn cloud_recognize(cloud: &CloudAsr, pcm: &[f32], live: bool) -> Result<crate::dictation::RemotePiece, String> {
        let (text, ms, gain_db) = match cloud.piece(pcm, live)? {
            Decoded::Piece(p) => (p.text, p.ms, p.gain_db),
            _ => Default::default(),
        };
        Ok(crate::dictation::RemotePiece { backend: valley_text::cloud_asr::BACKEND, empty: text.is_empty(), text, ms, gain_db })
    }

    #[no_mangle]
    extern "system" fn Java_local_valley_voice_Core_setCloud(mut env: JNIEnv, _: JClass, cloud: JString) {
        let next = serde_json::from_str(&string(&mut env, &cloud)).ok();
        *CLOUD.lock().unwrap() = next;
    }

    #[no_mangle]
    extern "system" fn Java_local_valley_voice_Core_testCloud(mut env: JNIEnv, _: JClass, key: JString) -> jstring {
        let key = string(&mut env, &key);
        reply_res(&env, CloudAsr { key, ..Default::default() }.probe().map(|ms| serde_json::json!({ "ms": ms })))
    }

    fn refresh_vocab(words: &[valley_text::dict::WordEntry]) {
        let next = valley_text::vocab_bias::top_terms(words, 30);
        if let Ok(mut g) = VOCAB.lock() {
            *g = next;
        }
    }

    fn jobs() -> Sender<Job> {
        JOBS.get_or_init(|| {
            let (tx, rx) = mpsc::channel();
            std::thread::Builder::new()
                .name("valley-asr".into())
                .spawn(move || {
                    worker(
                        rx,
                        |p| {
                            MODEL_STATE.store(1, Ordering::Release);
                            let t0 = std::time::Instant::now();
                            let res = Asr::open(p);
                            if res.is_ok() {
                                LAST_LOAD_MS.store(t0.elapsed().as_millis() as u64, Ordering::Release);
                                MODEL_STATE.store(2, Ordering::Release);
                            } else {
                                MODEL_STATE.store(0, Ordering::Release);
                            }
                            res
                        },
                        Asr::prefetch,
                        |pcm: &[f32], live: bool| -> Result<Option<crate::dictation::RemotePiece>, String> {
                            // 手动选了云端就每段都走云端；连不上时由识别线程退回本地模型。
                            let cloud = cloud();
                            if cloud.always() {
                                return cloud_recognize(&cloud, pcm, live).map(Some);
                            }
                            if !LAN_ASR.load(Ordering::Acquire) {
                                return Ok(None);
                            }
                            match lan_recognize(pcm, live) {
                                Ok(piece) => Ok(Some(piece)),
                                Err(e) => {
                                    LAN_ASR.store(false, Ordering::Release);
                                    Err(e)
                                }
                            }
                        },
                        |asr: &Asr| asr.backend_kind(),
                        |asr: &mut Asr, pcm: &[f32]| {
                            let vocab = VOCAB.lock().map(|v| v.clone()).unwrap_or_default();
                            asr.transcribe(pcm, &vocab)
                        },
                    );
                })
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
        let (next, vocab) = {
            let guard = STORE.lock().unwrap();
            match guard.as_ref() {
                Some(store) => (
                    Some(Arc::new(Dict::from_words(&store.words))),
                    Some(valley_text::vocab_bias::top_terms(&store.words.words, 30)),
                ),
                None => (None, None),
            }
        };
        if let Some(v) = vocab {
            if let Ok(mut g) = VOCAB.lock() {
                *g = v;
            }
        }
        if let Some(d) = next {
            *DICT.lock().unwrap() = Some(d);
        }
    }

    fn current_dict() -> Arc<Dict> {
        let mut guard = DICT.lock().unwrap();
        guard.get_or_insert_with(|| Arc::new(Dict::default())).clone()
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
                cache_jvm(&mut env);
                *DICT.lock().unwrap() = Some(Arc::new(dict));
                refresh_vocab(&handle.words.words);
                *STORE.lock().unwrap() = Some(handle);
                String::new()
            }
            Err(e) => {
                *DICT.lock().unwrap() = Some(Arc::new(Dict::build(&[], &Default::default(), &valley_text::dict::Vocab::builtin())));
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
        stop_idle_prefetch();
        MODEL_STATE.store(0, Ordering::Release);
        let _ = jobs().send(Job::Unload);
    }

    /// 键盘弹出且模型已在内存中时，若权重已被系统压入 ZRAM，提前在后台并行预读回内存。
    #[no_mangle]
    extern "system" fn Java_local_valley_voice_Core_prefetch(_: JNIEnv, _: JClass) {
        if MODEL_STATE.load(Ordering::Acquire) != 2 {
            return;
        }
        if CURRENT.lock().unwrap().is_some() {
            return;
        }
        let flag = Arc::new(AtomicBool::new(false));
        if let Some(prev) = PREFETCH_STOP.lock().unwrap().replace(flag.clone()) {
            prev.store(true, Ordering::Release);
        }
        let _ = jobs().send(Job::Prefetch(flag));
    }

    /// 返回当前识别模型内存装载状态（unloaded / loading / loaded）、加速后端与最近一次装载耗时。
    #[no_mangle]
    extern "system" fn Java_local_valley_voice_Core_modelRuntimeState(env: JNIEnv, _: JClass) -> jstring {
        let state = match MODEL_STATE.load(Ordering::Acquire) {
            1 => "loading",
            2 => "loaded",
            _ => "unloaded",
        };
        reply(&env, serde_json::json!({
            "state": state,
            "last_load_ms": LAST_LOAD_MS.load(Ordering::Acquire),
            "accel": asr::accel_info(),
        }))
    }

    #[no_mangle]
    extern "system" fn Java_local_valley_voice_Core_start(mut env: JNIEnv, _: JClass, model: JString, seq:jlong) {
        stop_idle_prefetch();
        clear_failed();
        cache_jvm(&mut env);
        crate::dictation::set_work_stage(0);
        LAN_ASR.store(false, Ordering::Release);
        let path = string(&mut env, &model);
        let mut current=CURRENT.lock().unwrap();
        SESSION.store(seq as u64,Ordering::Release);
        *current = Some(Dictation::new_at(jobs(), path));
    }

    /// 说完要怎么整理（同 [`Finish`]），开口时就给，前文才能边说边整理。
    #[no_mangle]
    extern "system" fn Java_local_valley_voice_Core_polishAhead(mut env: JNIEnv, _: JClass, how: JString, seq: jlong) {
        let how: Finish = serde_json::from_str(&string(&mut env, &how)).unwrap_or_default();
        let dict = current_dict();
        let mut current = CURRENT.lock().unwrap();
        if SESSION.load(Ordering::Acquire) != seq as u64 {
            return;
        }
        if let Some(d) = current.as_mut() {
            d.polish_ahead(how, dict);
        }
    }

    /// 开始录音后的 180ms 局域网探活结果：true 走电脑显卡识别，false/失败自动用本机模型。
    #[no_mangle]
    extern "system" fn Java_local_valley_voice_Core_setLanAsr(_: JNIEnv, _: JClass, on: jboolean) {
        LAN_ASR.store(on != 0, Ordering::Release);
    }

    /// 当前听写阶段：1 本地识别中，2 云端整理中，0 空闲。供悬浮球两段式进度轮询。
    #[no_mangle]
    extern "system" fn Java_local_valley_voice_Core_workStage(_: JNIEnv, _: JClass) -> jint {
        crate::dictation::work_stage() as jint
    }

    /// 停麦后立刻提交尾段识别，与读屏收尾并行。
    #[no_mangle]
    extern "system" fn Java_local_valley_voice_Core_flushTail(_: JNIEnv, _: JClass,seq:jlong) {
        stop_idle_prefetch();
        let mut current=CURRENT.lock().unwrap();
        if SESSION.load(Ordering::Acquire)!=seq as u64 {return}
        if let Some(d) = current.as_mut() {
            d.flush_tail();
        }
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
        crate::dictation::set_work_stage(0);
        clear_failed();
        CURRENT.lock().unwrap().take();
    }

    /// 阻塞到出结果。`how` 见 [`Finish`]，返回 [`crate::dictation::Outcome`] 或 `{"error":…}`。
    /// 先克隆 `Arc<Dict>` 立刻释放 `DICT` 锁，防止等识别/DeepSeek 联网期间卡住词典编辑和云同步。
    #[no_mangle]
    extern "system" fn Java_local_valley_voice_Core_finish(mut env: JNIEnv, _: JClass, how: JString,seq:jlong) -> jstring {
        let epoch=EPOCH.load(Ordering::SeqCst);
        let current={
            let mut current=CURRENT.lock().unwrap();
            if SESSION.load(Ordering::Acquire)==seq as u64 {current.take()} else {None}
        };
        finish_take(&mut env,&how,current,epoch)
    }

    #[no_mangle]
    extern "system" fn Java_local_valley_voice_Core_retryFailed(mut env:JNIEnv,_:JClass,how:JString)->jstring {
        let epoch=EPOCH.load(Ordering::SeqCst);
        let take=LAST_FAILED.lock().unwrap().take().filter(|(at,_)|at.elapsed().as_secs()<180).map(|(_,d)|d);
        finish_take(&mut env,&how,take,epoch)
    }

    fn finish_take(env:&mut JNIEnv,how:&JString,current:Option<Dictation>,epoch:u64)->jstring {
        let mut how: Finish = serde_json::from_str(&string(env,how)).unwrap_or_default();
        how.cloud=cloud();
        let Some(d)=current else {return reply_res(env,Err::<(),String>("录音已失效".into()))};
        // 尾段这时已经在识别了，写盘和它并行，不多等。
        if !how.audio.is_empty() {
            let _=d.save_wav(Path::new(&how.audio));
        }
        let backup=d.retry_copy();
        let out=d.finish_or_cloud(current_dict(),how,||EPOCH.load(Ordering::SeqCst)==epoch);
        if EPOCH.load(Ordering::SeqCst)==epoch {crate::dictation::set_work_stage(0);}
        if let (Err(error),Some(backup))=(&out,backup) {
            let mut slot=LAST_FAILED.lock().unwrap();
            if EPOCH.load(Ordering::SeqCst)==epoch {
                let now=std::time::Instant::now();
                *slot=Some((now,backup));
                std::thread::spawn(move||{
                    std::thread::sleep(std::time::Duration::from_secs(180));
                    let mut slot=LAST_FAILED.lock().unwrap();
                    if slot.as_ref().is_some_and(|(at,_)| *at==now){*slot=None;}
                });
                return reply_res(env,Ok(serde_json::json!({"error":error,"retryable":true})))
            }
        }
        reply_res(env,out)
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
    extern "system" fn Java_local_valley_voice_Core_listHistoryFiltered(
        mut env: JNIEnv,
        _: JClass,
        scope: JString,
        query: JString,
        start_ms: jlong,
        end_ms: jlong,
        offset: jint,
        limit: jint,
    ) -> jstring {
        let scope = string(&mut env, &scope);
        let query = string(&mut env, &query);
        let start = (start_ms > 0).then_some(start_ms);
        let end = (end_ms > 0).then_some(end_ms);
        let res = with_store(|s| {
            s.list_history_filtered(&scope, &query, start, end, offset.max(0) as usize, limit.max(1) as usize)
        });
        reply_res(&env, res)
    }

    #[no_mangle]
    extern "system" fn Java_local_valley_voice_Core_listHistoryDates(
        mut env: JNIEnv,
        _: JClass,
        scope: JString,
        query: JString,
    ) -> jstring {
        let scope = string(&mut env, &scope);
        let query = string(&mut env, &query);
        let res = with_store(|s| s.list_history_dates(&scope, &query));
        reply_res(&env, res)
    }

    #[no_mangle]
    extern "system" fn Java_local_valley_voice_Core_deleteHistory(mut env: JNIEnv, _: JClass, id: JString) -> jstring {
        let id = string(&mut env, &id);
        let res = with_store(|s| s.delete_history(&id)).map(|ok| serde_json::json!({ "deleted": ok }));
        reply_res(&env, res)
    }

    /// 清掉过期、超量和历史里已经删除的录音。
    #[no_mangle]
    extern "system" fn Java_local_valley_voice_Core_pruneAudio(mut env: JNIEnv, _: JClass, dir: JString) -> jstring {
        let dir = string(&mut env, &dir);
        let res = with_store(|s| s.prune_audio(Path::new(&dir), std::time::SystemTime::now()))
            .map(|n| serde_json::json!({ "removed": n }));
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
    extern "system" fn Java_local_valley_voice_Core_undoReceipts(
        mut env: JNIEnv,
        _: JClass,
        receipts_json: JString,
    ) -> jstring {
        let raw = string(&mut env, &receipts_json);
        let receipts: Vec<UndoWordOp> = match serde_json::from_str(&raw) {
            Ok(v) => v,
            Err(e) => return reply(&env, serde_json::json!({ "error": format!("撤销凭据无效：{e}") })),
        };
        let res = with_store(|s| s.undo_receipts(&receipts));
        if let Ok((UndoStatus::Reverted, _, _)) = res {
            sync_dict_from_store();
        }
        let val = res.map(|(status, words, sync_queued)| {
            serde_json::json!({
                "status": status,
                "sync_queued": sync_queued,
                "words": words,
            })
        });
        reply_res(&env, val)
    }

    #[no_mangle]
    extern "system" fn Java_local_valley_voice_Core_saveSnippet(
        mut env: JNIEnv,
        _: JClass,
        id: JString,
        triggers_json: JString,
        expansion_json: JString,
    ) -> jstring {
        let id = string(&mut env, &id);
        let id_opt = (!id.trim().is_empty()).then_some(id.as_str());
        let triggers: Vec<String> = serde_json::from_str(&string(&mut env, &triggers_json)).unwrap_or_default();
        let expansion = string(&mut env, &expansion_json);
        let res = with_store(|s| s.save_snippet(id_opt, triggers, expansion));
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

    // ------------------------------------------------------------------ 局域网直连同步 JNI

    #[no_mangle]
    extern "system" fn Java_local_valley_voice_Core_clip(mut env: JNIEnv, _: JClass, op: JString, arg: JString) -> jstring {
        let (op, arg) = (string(&mut env, &op), string(&mut env, &arg));
        // 只借目录和编号，读写图片时不占着词典和历史的锁。
        let res = with_store(|s| Ok((s.data_dir.clone(), s.device.clone()))).and_then(|(dir, me)| crate::clips::run(&dir, &me, &op, &arg));
        reply_res(&env, res)
    }

    #[no_mangle]
    extern "system" fn Java_local_valley_voice_Core_lanOffer(mut env: JNIEnv, _: JClass, input: JString) -> jstring {
        let raw = string(&mut env, &input);
        let res = with_store(|s| {
            let peer = serde_json::from_str(&raw).map_err(|_| "电脑版本列表无效".to_string())?;
            let local = valley_store::sync::lan::Replica { dir: &s.data_dir, owner: &s.owner, device: &s.device };
            let (delta, ack) = local.offer_with_ack(peer)?;
            Ok(serde_json::json!({ "delta": delta, "ack": ack }))
        });
        reply_res(&env, res)
    }

    #[no_mangle]
    extern "system" fn Java_local_valley_voice_Core_lanFinish(
        mut env: JNIEnv,
        _: JClass,
        input: JString,
        ack_json: JString,
    ) -> jstring {
        let raw = string(&mut env, &input);
        let raw_ack = string(&mut env, &ack_json);
        let res = with_store(|s| {
            let delta = serde_json::from_str(&raw).map_err(|_| "电脑直连数据无效".to_string())?;
            let ack: Option<valley_store::sync::lan::AckSnap> = if raw_ack.trim().is_empty() {
                None
            } else {
                Some(serde_json::from_str(&raw_ack).map_err(|_| "直连确认快照无效".to_string())?)
            };
            let local = valley_store::sync::lan::Replica { dir: &s.data_dir, owner: &s.owner, device: &s.device };
            let report = local.finish_with_ack(delta, ack.as_ref())?;
            if report.words_changed { s.reload_words_from_disk()?; }
            Ok(report)
        });
        if res.as_ref().is_ok_and(|r| r.words_changed) {
            sync_dict_from_store();
        }
        reply_res(&env, res)
    }

    #[no_mangle]
    extern "system" fn Java_local_valley_voice_Core_lanPendingCount(env: JNIEnv, _: JClass) -> jstring {
        let res = with_store(|s| s.lan_pending_count().map(|n| serde_json::json!({ "pending": n })));
        reply_res(&env, res)
    }

    // ------------------------------------------------------------------ DeepSeek 测速与单条翻译 JNI（不占 STORE/DICT 锁）

    #[no_mangle]
    extern "system" fn Java_local_valley_voice_Core_testApi(
        mut env: JNIEnv,
        _: JClass,
        base: JString,
        key: JString,
        model: JString,
    ) -> jstring {
        let base = string(&mut env, &base);
        let key = string(&mut env, &key);
        let model = string(&mut env, &model);
        let res = valley_text::polish::test_api_structured(&base, &key, &model);
        reply(&env, serde_json::to_value(res).unwrap_or_default())
    }

    #[no_mangle]
    extern "system" fn Java_local_valley_voice_Core_translateText(
        mut env: JNIEnv,
        _: JClass,
        base: JString,
        key: JString,
        model: JString,
        text: JString,
        lang_zh: JString,
        lang_native: JString,
    ) -> jstring {
        let api = valley_text::polish::DeepApi {
            base: string(&mut env, &base),
            key: string(&mut env, &key),
            model: string(&mut env, &model),
        };
        let text = string(&mut env, &text);
        let lang_zh = string(&mut env, &lang_zh);
        let lang_native = string(&mut env, &lang_native);
        let res = valley_text::polish::translate_text(&api, &text, &lang_zh, &lang_native);
        reply(&env, serde_json::to_value(res).unwrap_or_default())
    }

    /// 键盘「整理文字」：把输入框里已经有的字按口述整理的规矩理一遍。没整理成就给原因，不给原文冒充。
    #[no_mangle]
    extern "system" fn Java_local_valley_voice_Core_tidyText(mut env: JNIEnv, _: JClass, base: JString, key: JString, model: JString, text: JString) -> jstring {
        let api = valley_text::polish::DeepApi {
            base: string(&mut env, &base),
            key: string(&mut env, &key),
            model: string(&mut env, &model),
        };
        let text = string(&mut env, &text);
        if api.key.trim().is_empty() {
            return reply(&env, serde_json::json!({ "message": "先在山谷设置里填 DeepSeek 密钥" }));
        }
        let dict = current_dict();
        let (text, hits) = dict.apply(text.trim());
        let terms = valley_text::pipeline::terms(&dict, &text);
        let (out, _) = valley_text::pipeline::deep(&api, &text, &hits, &terms, "");
        let value = if out.used_fallback { serde_json::json!({ "message": out.note }) } else { serde_json::json!({ "text": out.text }) };
        reply(&env, value)
    }

    #[no_mangle]
    extern "system" fn Java_local_valley_voice_Core_askText(
        mut env: JNIEnv,
        _: JClass,
        base: JString,
        key: JString,
        model: JString,
        question: JString,
        selected: JString,
    ) -> jstring {
        let api = valley_text::polish::DeepApi {
            base: string(&mut env, &base),
            key: string(&mut env, &key),
            model: string(&mut env, &model),
        };
        let question = string(&mut env, &question);
        let selected = string(&mut env, &selected);
        let res = valley_text::polish::ask_text(&api, &question, &selected);
        reply(&env, serde_json::to_value(res).unwrap_or_default())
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

    /// 收词面板候选差异对：从原话与成品里提取 1~16 字非标点差异，返回 `[[wrong, right], ...]`。
    #[no_mangle]
    extern "system" fn Java_local_valley_voice_Core_suggestPairs(
        mut env: JNIEnv,
        _: JClass,
        raw: JString,
        polished: JString,
    ) -> jstring {
        let raw = string(&mut env, &raw);
        let polished = string(&mut env, &polished);
        let pairs = valley_text::learn::suggest_pairs(&raw, &polished);
        reply(&env, serde_json::json!(pairs))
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
        if let Ok((true, _, _, _)) = res {
            sync_dict_from_store();
        }
        let val = res.map(|(saved, word, receipt, sync_queued)| {
            serde_json::json!({
                "saved": saved,
                "word": word,
                "receipt": receipt,
                "sync_queued": sync_queued,
            })
        });
        reply_res(&env, val)
    }
}
