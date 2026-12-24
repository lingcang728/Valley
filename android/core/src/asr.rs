//! transcribe.cpp 0.6.0 的 C 接口，只绑山谷用到的几个。结构体布局和桌面端 `engine.rs` 一致。

use std::ffi::{c_char, c_int, c_void, CStr, CString};

use valley_text::speech::collapse_asr_loops;

#[repr(C)]
struct ModelLoadParams {
    struct_size: u64,
    backend: c_int,
    device: *mut c_void,
    no_mmap: bool,
    metadata_only: bool,
}

#[repr(C)]
struct SessionParams {
    struct_size: u64,
    n_threads: c_int,
    kv_type: c_int,
    n_ctx: i32,
}

#[repr(C)]
struct RunParams {
    struct_size: u64,
    task: c_int,
    timestamps: c_int,
    pnc: c_int,
    itn: c_int,
    diarize: c_int,
    language: *const c_char,
    target_language: *const c_char,
    keep_special_tags: bool,
    family: *mut c_void,
    spec_k_drafts: i32,
    vocabulary: *const *const c_char,
    n_vocabulary: i32,
    prompt: *const c_char,
    prefix: *const c_char,
    transcript_style: c_int,
}

const BACKEND_CPU: c_int = 1;
const STYLE_CLEAN: c_int = 2;
/// 天玑 9500 实测 4 线程最划算：8 线程只快 2%，却把小核也占满。
const THREADS: c_int = 4;

#[link(name = "transcribe")]
extern "C" {
    fn transcribe_log_set(f: unsafe extern "C" fn(c_int, *const c_char, *mut c_void), user: *mut c_void);
    fn transcribe_model_load_params_init(p: *mut ModelLoadParams);
    fn transcribe_model_load_file(path: *const c_char, p: *const ModelLoadParams, out: *mut *mut c_void) -> c_int;
    fn transcribe_model_free(model: *mut c_void);
    fn transcribe_session_params_init(p: *mut SessionParams);
    fn transcribe_session_init(model: *mut c_void, p: *const SessionParams, out: *mut *mut c_void) -> c_int;
    fn transcribe_session_free(session: *mut c_void);
    fn transcribe_run_params_init(p: *mut RunParams);
    fn transcribe_run(session: *mut c_void, pcm: *const f32, n: c_int, p: *const RunParams) -> c_int;
    fn transcribe_full_text(session: *mut c_void) -> *const c_char;
    fn transcribe_status_string(status: c_int) -> *const c_char;
}

#[link(name = "log")]
extern "C" {
    fn __android_log_write(priority: c_int, tag: *const c_char, text: *const c_char) -> c_int;
}

const LEVEL_WARN: c_int = 2;
const LEVEL_ERROR: c_int = 3;

/// 识别库的警告和错误进系统日志，其余太碎不要。日志里没有口述内容。
unsafe extern "C" fn log(level: c_int, text: *const c_char, _: *mut c_void) {
    if level == LEVEL_WARN || level == LEVEL_ERROR {
        __android_log_write(5, c"Valley".as_ptr(), text);
    }
}

pub struct Asr {
    model: *mut c_void,
    session: *mut c_void,
}

// 只有识别线程持有它，不会被并发调用。
unsafe impl Send for Asr {}

impl Asr {
    pub fn open(path: &str) -> Result<Self, String> {
        // 让大矩阵按 ARM i8mm 的布局重排（见 patches/transcribe-cpu-repack.patch），识别快一倍。
        std::env::set_var("TRANSCRIBE_CPU_REPACK", "1");
        let path = CString::new(path).map_err(|e| e.to_string())?;
        unsafe {
            transcribe_log_set(log, std::ptr::null_mut());
            let mut lp: ModelLoadParams = std::mem::zeroed();
            transcribe_model_load_params_init(&mut lp);
            lp.backend = BACKEND_CPU;
            let mut asr = Asr { model: std::ptr::null_mut(), session: std::ptr::null_mut() };
            let s = transcribe_model_load_file(path.as_ptr(), &lp, &mut asr.model);
            if s != 0 || asr.model.is_null() {
                return Err(format!("识别模型装载失败：{}", why(s)));
            }
            let mut sp: SessionParams = std::mem::zeroed();
            transcribe_session_params_init(&mut sp);
            sp.n_threads = THREADS;
            let s = transcribe_session_init(asr.model, &sp, &mut asr.session);
            if s != 0 || asr.session.is_null() {
                return Err(format!("识别会话建立失败：{}", why(s)));
            }
            Ok(asr)
        }
    }

    pub fn transcribe(&mut self, pcm: &[f32]) -> Result<String, String> {
        unsafe {
            let mut rp: RunParams = std::mem::zeroed();
            transcribe_run_params_init(&mut rp);
            rp.language = c"zh".as_ptr();
            rp.timestamps = 0;
            rp.transcript_style = STYLE_CLEAN;
            let s = transcribe_run(self.session, pcm.as_ptr(), pcm.len() as c_int, &rp);
            if s != 0 {
                return Err(why(s));
            }
            let t = transcribe_full_text(self.session);
            if t.is_null() {
                return Ok(String::new());
            }
            Ok(collapse_asr_loops(CStr::from_ptr(t).to_string_lossy().trim()))
        }
    }
}

impl Drop for Asr {
    fn drop(&mut self) {
        unsafe {
            if !self.session.is_null() {
                transcribe_session_free(self.session);
            }
            if !self.model.is_null() {
                transcribe_model_free(self.model);
            }
        }
    }
}

unsafe fn why(status: c_int) -> String {
    CStr::from_ptr(transcribe_status_string(status)).to_string_lossy().into_owned()
}