//! 安卓端的 JNI 入口，对应 Kotlin 的 `Core`。

#[cfg(target_os = "android")]
mod asr;
pub mod dictation;

#[cfg(target_os = "android")]
mod bridge {
    use std::path::Path;
    use std::sync::mpsc::{self, Sender};
    use std::sync::{Mutex, OnceLock};

    use jni::objects::{JClass, JShortArray, JString};
    use jni::sys::{jint, jstring};
    use jni::JNIEnv;
    use valley_text::dict::Dict;

    use crate::asr::Asr;
    use crate::dictation::{worker, Dictation, Finish, Job};

    static JOBS: OnceLock<Mutex<Sender<Job>>> = OnceLock::new();
    static DICT: Mutex<Option<Dict>> = Mutex::new(None);
    static CURRENT: Mutex<Option<Dictation>> = Mutex::new(None);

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

    /// 读词典目录（和电脑上同样的三个文件），没有就用自带的。返回错误信息或空串。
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

    /// 仅返回脱敏后的字数统计，用于验证不同应用的读屏效果，不返回屏幕原文。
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
        reply(&env, match out {
            Ok(o) => serde_json::to_value(o).unwrap_or_default(),
            Err(e) => serde_json::json!({ "error": e }),
        })
    }
}