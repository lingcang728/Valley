//! transcribe.cpp 0.6.0 的 C 接口，只绑山谷用到的几个。结构体布局和桌面端 `engine.rs` 一致。
//! 启用 Arm KleidiAI + Armv9.2 SME2（见 scripts/build-android.ps1），直接加速 Cohere 2.0 全部 Q4_K / Q8_0 矩阵权重。

use std::ffi::{c_char, c_int, c_void, CStr, CString};
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::time::{Duration, Instant};
use std::sync::{Mutex, OnceLock};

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
/// 4 线程对齐天玑 9500 的 1×C1-Ultra + 3×C1-Premium 大核簇，避免跨簇忙等屏障拖慢。
const THREADS: c_int = 4;

#[link(name = "transcribe")]
extern "C" {
    fn transcribe_log_set(f: unsafe extern "C" fn(c_int, *const c_char, *mut c_void), user: *mut c_void);
    fn transcribe_model_load_params_init(p: *mut ModelLoadParams);
    fn transcribe_model_load_file(path: *const c_char, p: *const ModelLoadParams, out: *mut *mut c_void) -> c_int;
    fn transcribe_model_free(model: *mut c_void);
    fn valley_repacked_buffer(model: *mut c_void, index: usize, size: *mut usize) -> *mut c_void;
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

const LEVEL_INFO: c_int = 1;
const LEVEL_WARN: c_int = 2;
const LEVEL_ERROR: c_int = 3;

const ACCEL_FLAG_KLEIDI: u8 = 1;
const ACCEL_FLAG_REPACK: u8 = 2;

static ACCEL_FLAGS: AtomicU8 = AtomicU8::new(0);
static ACCEL_INFO: Mutex<String> = Mutex::new(String::new());

pub fn accel_info() -> String {
    ACCEL_INFO.lock().map(|g| g.clone()).unwrap_or_default()
}

fn format_accel(flags: u8, sme2: bool) -> String {
    match (flags & ACCEL_FLAG_KLEIDI != 0, flags & ACCEL_FLAG_REPACK != 0) {
        (true, true) => {
            if sme2 { "KleidiAI SME2 + Repack".into() } else { "KleidiAI + Repack".into() }
        }
        (true, false) => {
            if sme2 { "KleidiAI SME2".into() } else { "KleidiAI NEON".into() }
        }
        (false, true) => "CPU Repack (i8mm)".into(),
        (false, false) => {
            if sme2 { "CPU (SME2 可用)".into() } else { "CPU".into() }
        }
    }
}

/// 仅记录引擎级告警、错误与权重加速布局（绝不记录任何口述内容）。
unsafe extern "C" fn log(level: c_int, text: *const c_char, _: *mut c_void) {
    if text.is_null() {
        return;
    }
    if level == LEVEL_INFO {
        let msg = CStr::from_ptr(text).to_string_lossy();
        if msg.contains("repacked into") || msg.contains("kleidiai:") {
            let mut add = 0u8;
            if msg.contains("CPU_KLEIDIAI") {
                add |= ACCEL_FLAG_KLEIDI;
            }
            if msg.contains("CPU_REPACK") {
                add |= ACCEL_FLAG_REPACK;
            }
            if add != 0 {
                let flags = ACCEL_FLAGS.fetch_or(add, Ordering::Relaxed) | add;
                if let Ok(mut g) = ACCEL_INFO.lock() {
                    *g = format_accel(flags, has_sme2_cpu());
                }
            }
            __android_log_write(4, c"Valley".as_ptr(), text);
        }
    } else if level == LEVEL_WARN || level == LEVEL_ERROR {
        __android_log_write(5, c"Valley".as_ptr(), text);
    }
}

fn has_sme2_cpu() -> bool {
    std::fs::read_to_string("/proc/cpuinfo")
        .map(|s| s.split_whitespace().any(|tok| tok == "sme2"))
        .unwrap_or(false)
}

/// 从 `(cpu_id, max_freq)` 列表挑选最高频的 `n` 颗大核；全同频或核心数不足时不绑核。
fn pick_top_freq_cpus(mut freqs: Vec<(usize, u64)>, n: usize) -> Vec<usize> {
    if n == 0 || freqs.len() <= n {
        return Vec::new();
    }
    let min_f = freqs.iter().map(|&(_, f)| f).min().unwrap_or(0);
    let max_f = freqs.iter().map(|&(_, f)| f).max().unwrap_or(0);
    if max_f <= min_f {
        return Vec::new();
    }
    // 频率高的优先，同频取编号更大的核（通常对应更高性能簇）。
    freqs.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| b.0.cmp(&a.0)));
    freqs.into_iter().take(n).map(|(id, _)| id).collect()
}

/// 将识别线程绑定到最高频大核簇（ggml 子线程池自动继承），避免 M=1 解码漂移到低频核。
#[cfg(target_os = "android")]
fn set_cpu_affinity(cpus: &[usize]) {
    #[repr(C)]
    struct CpuSet([usize; 16]);
    extern "C" {
        fn sched_setaffinity(pid: c_int, cpusetsize: usize, mask: *const CpuSet) -> c_int;
    }
    if cpus.is_empty() {
        return;
    }
    let mut set = CpuSet([0; 16]);
    let word_bits = usize::BITS as usize;
    for &cpu in cpus {
        let idx = cpu / word_bits;
        if idx < set.0.len() {
            set.0[idx] |= 1usize << (cpu % word_bits);
        }
    }
    unsafe {
        let _ = sched_setaffinity(0, std::mem::size_of::<CpuSet>(), &set);
    }
}

/// 冷装载前先放开全部在线核心，让 8 核并行重排 666 个矩阵权重。
#[cfg(target_os = "android")]
fn unpin_all_cores() {
    let mut all = Vec::new();
    for cpu in 0..32usize {
        if std::path::Path::new(&format!("/sys/devices/system/cpu/cpu{cpu}")).exists() {
            all.push(cpu);
        }
    }
    set_cpu_affinity(&all);
}

/// 最高频大核列表只读一次 sysfs 并缓存；之后每次推理前微秒级重绑，修复退后台后内核 cpuset 洗掉亲和性、
/// 回到前台却永久锁死在 4 颗小核（cpu0-3）的问题。
#[cfg(target_os = "android")]
fn big_cores(n: usize) -> &'static [usize] {
    static BIG_CORES: OnceLock<Vec<usize>> = OnceLock::new();
    BIG_CORES.get_or_init(|| {
        let mut freqs = Vec::new();
        for cpu in 0..32usize {
            let p = format!("/sys/devices/system/cpu/cpu{cpu}/cpufreq/cpuinfo_max_freq");
            if let Ok(raw) = std::fs::read_to_string(p) {
                if let Ok(f) = raw.trim().parse::<u64>() {
                    if f > 0 {
                        freqs.push((cpu, f));
                    }
                }
            }
        }
        pick_top_freq_cpus(freqs, n)
    })
}

/// 将识别线程绑定到最高频大核簇（ggml 子线程池自动继承），避免 M=1 解码漂移到低频核。
#[cfg(target_os = "android")]
fn pin_big_cores(n: usize) {
    set_cpu_affinity(big_cores(n));
}

pub struct Asr {
    model: *mut c_void,
    session: *mut c_void,
}

// 只有识别线程持有它，不会被并发调用。
unsafe impl Send for Asr {}

impl Asr {
    pub fn open(path: &str) -> Result<Self, String> {
        // 混合加速：编码器(GEMM)走 Arm KleidiAI SME2，解码器(M=1 GEMV)与旧机走 CPU_REPACK。
        // 天玑 9500 实测 GGML_KLEIDIAI_SME=3 + 大核亲和性把 6.5s 语音从 1910ms 压到 1054ms (6x 实时)；
        // 注意不要设 GGML_TOTAL_THREADS，会触发上游 KleidiAI 单槽打包缺陷导致空输出。
        std::env::set_var("TRANSCRIBE_CPU_REPACK", "1");
        let sme2 = has_sme2_cpu();
        if sme2 && std::env::var_os("GGML_KLEIDIAI_SME").is_none() {
            std::env::set_var("GGML_KLEIDIAI_SME", "3");
        }
        // 冷装载放开全部核心做并行重排；装载完成后再把推理线程池锁到最高频 4 核。
        unpin_all_cores();
        ACCEL_FLAGS.store(0, Ordering::Relaxed);
        if let Ok(mut g) = ACCEL_INFO.lock() {
            g.clear();
        }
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
            pin_big_cores(THREADS as usize);
            let mut sp: SessionParams = std::mem::zeroed();
            transcribe_session_params_init(&mut sp);
            sp.n_threads = THREADS;
            let s = transcribe_session_init(asr.model, &sp, &mut asr.session);
            if s != 0 || asr.session.is_null() {
                return Err(format!("识别会话建立失败：{}", why(s)));
            }
            let flags = ACCEL_FLAGS.load(Ordering::Relaxed);
            if let Ok(mut g) = ACCEL_INFO.lock() {
                if g.is_empty() {
                    *g = format_accel(flags, sme2);
                }
            }
            Ok(asr)
        }
    }

    /// 手机待机后模型对象还在，权重却可能已被换出。只在录音时预读，不锁页、不保活。
    pub fn prefetch(&mut self, stop: &AtomicBool) {
        let swap_kb = std::fs::read_to_string("/proc/self/status").ok().and_then(|s| {
            s.lines().find_map(|line| line.strip_prefix("VmSwap:"))?
                .split_whitespace().next()?.parse::<usize>().ok()
        }).unwrap_or(0);
        if swap_kb < 64 * 1024 {
            return;
        }
        let deadline = Instant::now() + Duration::from_secs(2);
        const CHUNK: usize = 8 * 1024 * 1024;
        // 只有识别线程拥有模型，整个调用期间不会卸载或改动缓冲区。
        unsafe {
            let page = libc::sysconf(libc::_SC_PAGESIZE);
            if page <= 0 { return; }
            let page = page as usize;
            for i in 0.. {
                let mut size = 0;
                let base = valley_repacked_buffer(self.model, i, &mut size);
                if base.is_null() { break; }
                let start = (base as usize).next_multiple_of(page);
                let end = (base as usize + size) / page * page;
                for addr in (start..end).step_by(CHUNK) {
                    if stop.load(Ordering::Acquire) || Instant::now() >= deadline { return; }
                    // 旧内核不支持时直接回到正常按需调页。
                    if libc::madvise(addr as *mut _, CHUNK.min(end - addr), libc::MADV_POPULATE_READ) != 0 {
                        return;
                    }
                }
            }
        }
    }

    pub fn transcribe(&mut self, pcm: &[f32]) -> Result<String, String> {
        // 进程从后台回到前台后内核可能已把亲和性洗回小核，每次推理前重新绑回最高频大核（微秒级）。
        #[cfg(target_os = "android")]
        pin_big_cores(THREADS as usize);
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
