//! JNI 入口，对应 Kotlin 的 `Pinyin`。只在它的那条后台线程上调。

use crate::{decoder::Tune, lexicon::Lexicon, session::Session};
use jni::objects::{JClass, JString};
use jni::sys::{jboolean, jbyteArray, jint};
use jni::JNIEnv;
use std::sync::Mutex;

static SESSION: Mutex<Option<Session>> = Mutex::new(None);

fn with<R>(or: R, f: impl FnOnce(&mut Session) -> R) -> R {
    // 出过一次错也别把键盘整个锁死。
    SESSION.lock().unwrap_or_else(|e| e.into_inner()).as_mut().map_or(or, f)
}

/// 候选里有生僻字，JNI 的修改版 UTF-8 装不下，统一交字节数组给 Kotlin 解码。
fn pack(env: &JNIEnv, parts: Vec<String>) -> jbyteArray {
    env.byte_array_from_slice(parts.join("\u{1f}").as_bytes()).map_or(std::ptr::null_mut(), |a| a.into_raw())
}

fn listed(s: &Session, from: usize, count: usize) -> impl Iterator<Item = String> + '_ {
    s.candidates().iter().skip(from).take(count).flat_map(|c| [c.text(), s.reading(c)])
}

#[no_mangle]
extern "system" fn Java_local_valley_voice_ime_Pinyin_nativeLoose(_: JNIEnv, _: JClass, level: jint) {
    with((), |s| s.set_loose(level.clamp(0, 3) as u8))
}

#[no_mangle]
extern "system" fn Java_local_valley_voice_ime_Pinyin_nativeNext(env: JNIEnv, _: JClass, count: jint) -> jbyteArray {
    pack(&env, with(Vec::new(), |s| s.next(count.max(0) as usize)))
}

#[no_mangle]
extern "system" fn Java_local_valley_voice_ime_Pinyin_nativeOpen(mut env: JNIEnv, _: JClass, lexicon: JString, learned: JString) -> jboolean {
    let mut path = |s: &JString| env.get_string(s).map(String::from).unwrap_or_default();
    let (lexicon, learned) = (path(&lexicon), path(&learned));
    let Ok(lexicon) = Lexicon::open(lexicon.as_ref()) else { return 0 };
    *SESSION.lock().unwrap_or_else(|e| e.into_inner()) = Some(Session::open(lexicon, Some(learned.into()), Tune::default()));
    1
}

#[no_mangle]
extern "system" fn Java_local_valley_voice_ime_Pinyin_nativeSet(mut env: JNIEnv, _: JClass, input: JString) {
    let input: String = env.get_string(&input).map(Into::into).unwrap_or_default();
    with((), |s| s.set(&input));
}

#[no_mangle]
extern "system" fn Java_local_valley_voice_ime_Pinyin_nativeSelect(_: JNIEnv, _: JClass, index: jint, learn: jboolean) {
    with((), |s| s.select(index as usize, learn != 0));
}

/// 候选里的这个词是不是学来的；[forget] 为真就顺手忘掉，返回忘成没有。
#[no_mangle]
extern "system" fn Java_local_valley_voice_ime_Pinyin_nativeLearned(env: JNIEnv, _: JClass, word: jni::objects::JByteArray, forget: jboolean) -> jboolean {
    let word = String::from_utf8_lossy(&env.convert_byte_array(&word).unwrap_or_default()).into_owned();
    with(false, |s| if forget != 0 { s.forget(&word) } else { s.knows(&word) }) as jboolean
}

#[no_mangle]
extern "system" fn Java_local_valley_voice_ime_Pinyin_nativeEmoji(env: JNIEnv, _: JClass, table: jni::objects::JByteArray) {
    let table = env.convert_byte_array(&table).unwrap_or_default();
    with((), |s| s.set_emoji(&String::from_utf8_lossy(&table)));
}

#[no_mangle]
extern "system" fn Java_local_valley_voice_ime_Pinyin_nativeEnglish(env: JNIEnv, _: JClass, table: jni::objects::JByteArray) {
    let table = env.convert_byte_array(&table).unwrap_or_default();
    with((), |s| s.english.load(&String::from_utf8_lossy(&table)));
}

#[no_mangle]
extern "system" fn Java_local_valley_voice_ime_Pinyin_nativeComplete(mut env: JNIEnv, _: JClass, typed: JString, count: jint) -> jbyteArray {
    let typed: String = env.get_string(&typed).map(Into::into).unwrap_or_default();
    pack(&env, with(Vec::new(), |s| s.english.complete(&typed, count as usize)))
}

/// 首选那句由哪些词拼成。
#[no_mangle]
extern "system" fn Java_local_valley_voice_ime_Pinyin_nativeLine(env: JNIEnv, _: JClass) -> jbyteArray {
    pack(&env, with(Vec::new(), |s| s.line().iter().map(|p| p.text.clone()).collect()))
}

/// 首选里第 [i] 个词能换成什么。
#[no_mangle]
extern "system" fn Java_local_valley_voice_ime_Pinyin_nativeSwaps(env: JNIEnv, _: JClass, i: jint) -> jbyteArray {
    pack(&env, with(Vec::new(), |s| s.swaps(i as usize).iter().map(|w| w.text()).collect()))
}

#[no_mangle]
extern "system" fn Java_local_valley_voice_ime_Pinyin_nativeSwap(_: JNIEnv, _: JClass, i: jint, j: jint) {
    with((), |s| s.swap(i as usize, j as usize));
}

/// 个人词库里的词，用换行隔开。
#[no_mangle]
extern "system" fn Java_local_valley_voice_ime_Pinyin_nativeLend(env: JNIEnv, _: JClass, words: jni::objects::JByteArray) {
    let words = String::from_utf8(env.convert_byte_array(&words).unwrap_or_default()).unwrap_or_default();
    with((), |s| s.lend(&words.lines().collect::<Vec<_>>()));
}

/// 上屏的字（取走就没了）、输入码、已选定的字、没选的从第几个字符开始，然后是前 [count] 个候选和读音。
#[no_mangle]
extern "system" fn Java_local_valley_voice_ime_Pinyin_nativeState(env: JNIEnv, _: JClass, count: jint) -> jbyteArray {
    let parts = with(vec![String::new(); 4], |s| {
        let mut out = vec![s.take_commit(), s.input().to_string(), s.fixed_text(), s.open_at().to_string()];
        out.extend(listed(s, 0, count as usize));
        out
    });
    pack(&env, parts)
}

#[no_mangle]
extern "system" fn Java_local_valley_voice_ime_Pinyin_nativeMore(env: JNIEnv, _: JClass, from: jint, count: jint) -> jbyteArray {
    let parts = with(Vec::new(), |s| listed(s, from as usize, count as usize).collect());
    pack(&env, parts)
}
