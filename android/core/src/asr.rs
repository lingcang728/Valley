//! transcribe.cpp 0.6.0 的 C 接口，只绑山谷用到的几个。结构体布局和桌面端 `engine.rs` 一致。
//! 启用 Arm KleidiAI + Armv9.2 SME2（见 scripts/build-android.ps1），直接加速 Cohere 2.0 全部 Q4_K / Q8_0 矩阵权重。

use std::ffi::{c_char, c_int, c_void, CStr, CString};
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::time::{Duration, Instant};
use std::sync::{Mutex, OnceLock};

use crate::dictation::Failure;
use valley_text::speech::collapse_asr_loops;
use valley_text::vocab_bias;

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

#[repr(C)]
struct Timings {
    struct_size: u64,
    load_ms: f32,
    mel_ms: f32,
    encode_ms: f32,
    decode_ms: f32,
}

const BACKEND_CPU: c_int = 1;
const STYLE_CLEAN: c_int = 2;
const FEATURE_VOCABULARY: c_int = 7;
/// 4 线程对齐天玑 9500 的 1×C1-Ultra + 3×C1-Premium 大核簇，避免跨簇忙等屏障拖慢。
const THREADS: c_int = 4;
/// 写满长度、陷入重复：两种都没读完声音，但会话里留着已认出的文字。
const OUTPUT_TRUNCATED: c_int = 18;
const OUTPUT_REPETITION: c_int = 19;

#[link(name = "transcribe")]
extern "C" {
    fn transcribe_log_set(f: unsafe extern "C" fn(c_int, *const c_char, *mut c_void), user: *mut c_void);
    fn transcribe_model_load_params_init(p: *mut ModelLoadParams);
    fn transcribe_model_load_file(path: *const c_char, p: *const ModelLoadParams, out: *mut *mut c_void) -> c_int;
    fn transcribe_model_free(model: *mut c_void);
    fn valley_repacked_buffer(model: *mut c_void, index: usize, size: *mut usize) -> *mut c_void;
    fn valley_bind_cpu_threadpool(model: *mut c_void, n_threads: c_int, cpu_ids: *const c_int, n_cpu_ids: c_int) -> c_int;
    fn valley_prepare_cpu_threadpool(
        model: *mut c_void,
        session: *mut c_void,
        n_threads: c_int,
        cpu_ids: *const c_int,
        n_cpu_ids: c_int,
    ) -> c_int;
    fn valley_pause_cpu_threadpool(model: *mut c_void);
    fn valley_unbind_cpu_threadpool(model: *mut c_void);
    fn transcribe_session_params_init(p: *mut SessionParams);
    fn transcribe_session_init(model: *mut c_void, p: *const SessionParams, out: *mut *mut c_void) -> c_int;
    fn transcribe_session_free(session: *mut c_void);
    fn transcribe_run_params_init(p: *mut RunParams);
    fn transcribe_run(session: *mut c_void, pcm: *const f32, n: c_int, p: *const RunParams) -> c_int;
    fn transcribe_full_text(session: *mut c_void) -> *const c_char;
    fn transcribe_timings_init(out: *mut Timings);
    fn transcribe_get_timings(session: *const c_void, out: *mut Timings) -> c_int;
    fn transcribe_model_supports(model: *const c_void, feature: c_int) -> bool;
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

/// 读取进程当前 cpuset 允许的核心列表（微秒级，读取 `/proc/self/status`）。
#[cfg(target_os = "android")]
fn read_allowed_cpus() -> (String, Vec<usize>) {
    let raw = std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|s| {
            s.lines()
                .find_map(|line| line.strip_prefix("Cpus_allowed_list:"))
                .map(|v| v.trim().to_string())
        })
        .unwrap_or_default();
    let parsed = crate::cpu::parse_cpu_list(&raw);
    (raw, parsed)
}

/// 将线程绑定到指定核心集合。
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
    let (_, allowed) = read_allowed_cpus();
    if !allowed.is_empty() {
        set_cpu_affinity(&allowed);
        return;
    }
    let mut all = Vec::new();
    for cpu in 0..32usize {
        if std::path::Path::new(&format!("/sys/devices/system/cpu/cpu{cpu}")).exists() {
            all.push(cpu);
        }
    }
    set_cpu_affinity(&all);
}

/// 各核最高频率只读一次 sysfs 并缓存。
#[cfg(target_os = "android")]
fn cpu_freqs() -> &'static [(usize, u64)] {
    static CPU_FREQS: OnceLock<Vec<(usize, u64)>> = OnceLock::new();
    CPU_FREQS.get_or_init(|| {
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
        freqs
    })
}

/// 按当前 cpuset 允许集合实时挑选最优大核与有效线程数。
#[cfg(target_os = "android")]
fn active_cores(n: usize) -> (String, Vec<usize>, usize) {
    let (raw, allowed) = read_allowed_cpus();
    let (cores, eff) = crate::cpu::pick_active_cores(cpu_freqs(), &allowed, n);
    (raw, cores, eff)
}

pub struct Asr {
    model: *mut c_void,
    session: *mut c_void,
    supports_vocabulary: bool,
}

// 只有识别线程持有它，不会被并发调用。
unsafe impl Send for Asr {}

impl Asr {
    pub fn open(path: &str) -> Result<Self, String> {
        // 混合加速只对 Cohere 2.0 的权重布局验证过（混合分流重排把编码器送 SME2、解码器送 CPU_REPACK）。
        // 轻量档 Fun-ASR / Qwen3 的混合重排会在 ggml_backend_sched_split_graph 崩溃，故只在 Cohere 上启用。
        // 注意不要设 GGML_TOTAL_THREADS，会触发上游 KleidiAI 单槽打包缺陷导致空输出。
        let cohere = path.to_ascii_lowercase().contains("cohere");
        if cohere {
            std::env::set_var("TRANSCRIBE_CPU_REPACK", "1");
            std::env::set_var("TRANSCRIBE_COHERE_STATIC_CPU", "1");
            if has_sme2_cpu() && std::env::var_os("GGML_KLEIDIAI_SME").is_none() {
                std::env::set_var("GGML_KLEIDIAI_SME", "3");
            }
        } else {
            std::env::remove_var("TRANSCRIBE_CPU_REPACK");
            std::env::remove_var("TRANSCRIBE_COHERE_STATIC_CPU");
            std::env::remove_var("GGML_KLEIDIAI_SME");
        }
        let sme2 = has_sme2_cpu();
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
            let mut asr = Asr { model: std::ptr::null_mut(), session: std::ptr::null_mut(), supports_vocabulary: false };
            let s = transcribe_model_load_file(path.as_ptr(), &lp, &mut asr.model);
            if s != 0 || asr.model.is_null() {
                return Err(format!("识别模型装载失败：{}", why(s)));
            }
            asr.supports_vocabulary = transcribe_model_supports(asr.model, FEATURE_VOCABULARY);
            // 模型级持久大核线程池：一次创建并初始暂停，避免空闲时忙等发热；
            // 每次推理前由 valley_prepare_cpu_threadpool 对主线程和全部工作线程按当前 cpuset 一对一重绑。
            let (_, cores, _) = active_cores(THREADS as usize);
            let ids: Vec<c_int> = cores.iter().map(|&c| c as c_int).collect();
            let bound = valley_bind_cpu_threadpool(
                asr.model,
                THREADS,
                if ids.is_empty() { std::ptr::null() } else { ids.as_ptr() },
                ids.len() as c_int,
            );
            if bound != 0 {
                __android_log_write(
                    5,
                    c"Valley".as_ptr(),
                    c"valley_bind_cpu_threadpool failed; using disposable threadpool".as_ptr(),
                );
            }
            let mut sp: SessionParams = std::mem::zeroed();
            transcribe_session_params_init(&mut sp);
            sp.n_threads = THREADS;
            sp.kv_type = 2; // TRANSCRIBE_KV_TYPE_F16：半精度 KV Cache，减半解码注意力的内存带宽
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

    /// 本地识别后端标识（写进历史 meta_json 的 asr_backend）。
    pub fn backend_kind(&self) -> &'static str {
        if self.supports_vocabulary { "local_fast" } else { "local_sme2" }
    }

    /// 手机待机/切后台后 ColorOS `osense.compress` 会把 2 GB 匿名重排权重压进 ZRAM。
    /// 只在键盘弹出或开口录音时用 4 线程并行 `MADV_POPULATE_READ` 预读回内存，不锁页、不保活；
    /// 停麦、取消或超过 2 秒截止时间立即停止。
    pub fn prefetch(&mut self, stop: &AtomicBool) {
        let read_swap_kb = || -> usize {
            std::fs::read_to_string("/proc/self/status")
                .ok()
                .and_then(|s| {
                    s.lines()
                        .find_map(|line| line.strip_prefix("VmSwap:"))?
                        .split_whitespace()
                        .next()?
                        .parse::<usize>()
                        .ok()
                })
                .unwrap_or(0)
        };
        let swap_before_kb = read_swap_kb();
        if swap_before_kb < 32 * 1024 {
            return;
        }
        let started = Instant::now();
        let deadline = started + Duration::from_secs(2);
        const CHUNK: usize = 4 * 1024 * 1024;
        let mut ranges: Vec<(usize, usize)> = Vec::new();
        // 只有识别线程拥有模型，整个调用期间不会卸载或改动缓冲区。
        unsafe {
            let page = libc::sysconf(libc::_SC_PAGESIZE);
            if page <= 0 {
                return;
            }
            let page = page as usize;
            for i in 0.. {
                let mut size = 0;
                let base = valley_repacked_buffer(self.model, i, &mut size);
                if base.is_null() {
                    break;
                }
                let start = (base as usize).next_multiple_of(page);
                let end = (base as usize + size) / page * page;
                for addr in (start..end).step_by(CHUNK) {
                    ranges.push((addr, CHUNK.min(end - addr)));
                }
            }
        }
        if ranges.is_empty() {
            return;
        }
        let cursor = std::sync::atomic::AtomicUsize::new(0);
        let done = std::sync::atomic::AtomicUsize::new(0);
        let failed = AtomicBool::new(false);
        let workers = (THREADS as usize).min(ranges.len()).max(1);
        std::thread::scope(|scope| {
            let run = || {
                loop {
                    if stop.load(Ordering::Acquire)
                        || failed.load(Ordering::Acquire)
                        || Instant::now() >= deadline
                    {
                        return;
                    }
                    let idx = cursor.fetch_add(1, Ordering::Relaxed);
                    let Some(&(addr, len)) = ranges.get(idx) else {
                        return;
                    };
                    let ret = unsafe { libc::madvise(addr as *mut _, len, libc::MADV_POPULATE_READ) };
                    if ret != 0 {
                        failed.store(true, Ordering::Release);
                        return;
                    }
                    done.fetch_add(1, Ordering::Relaxed);
                }
            };
            for _ in 1..workers {
                scope.spawn(run);
            }
            run();
        });
        let swap_after_kb = read_swap_kb();
        let msg = format!(
            "ASR_PREFETCH swap={}MB->{}MB chunks={}/{} ms={} stopped={}",
            swap_before_kb / 1024,
            swap_after_kb / 1024,
            done.load(Ordering::Relaxed),
            ranges.len(),
            started.elapsed().as_millis(),
            stop.load(Ordering::Acquire),
        );
        if let Ok(c) = CString::new(msg) {
            unsafe {
                __android_log_write(4, c"Valley".as_ptr(), c.as_ptr());
            }
        }
    }

    /// 单段识别。支持 vocabulary 的模型（如 Qwen3-ASR）会带上 Top-30 专名词表；
    /// 若末尾分句完全由词表词拼成（静音回声幻觉），立刻用空词表对同一段音频重验并裁掉回声。
    pub fn transcribe(&mut self, pcm: &[f32], vocab: &[String]) -> Result<String, Failure> {
        struct PoolPause(*mut c_void);
        impl Drop for PoolPause {
            fn drop(&mut self) {
                unsafe { valley_pause_cpu_threadpool(self.0); }
            }
        }
        // 退后台后内核 cpuset 会洗掉整个进程（含全部 ggml 工作线程）的亲和性掩码：
        // 每次推理前读取当前允许核心，对主线程（绑超大核）与全部持久工作线程一起一对一重绑，
        // 若被系统限制核心数则同步收紧本次线程数防 ggml_barrier 超订雪崩；推理结束立刻暂停线程池。
        let (allowed_str, cores, eff_threads) = active_cores(THREADS as usize);
        let ids: Vec<c_int> = cores.iter().map(|&c| c as c_int).collect();
        let bound_threads = unsafe {
            valley_prepare_cpu_threadpool(
                self.model,
                self.session,
                eff_threads as c_int,
                if ids.is_empty() { std::ptr::null() } else { ids.as_ptr() },
                ids.len() as c_int,
            )
        };
        let _pause = PoolPause(self.model);
        let use_vocab = self.supports_vocabulary && !vocab.is_empty();
        let out = if !use_vocab {
            self.run_once(pcm, None)
        } else {
            let first = self.run_once(pcm, Some(vocab))?;
            if !vocab_bias::is_vocabulary_echo(&first, vocab) {
                Ok(first)
            } else {
                let clean = self.run_once(pcm, None)?;
                if !vocab_bias::contains_any_term(&clean, vocab) {
                    Ok(clean)
                } else {
                    Ok(first)
                }
            }
        };
        unsafe {
            let mut tm: Timings = std::mem::zeroed();
            transcribe_timings_init(&mut tm);
            if transcribe_get_timings(self.session, &mut tm) == 0 {
                let msg = format!(
                    "ASR_PERF audio={}ms mel={:.0}ms enc={:.0}ms dec={:.0}ms thr={} allowed={} pin={:?}",
                    pcm.len() * 1000 / 16000,
                    tm.mel_ms,
                    tm.encode_ms,
                    tm.decode_ms,
                    bound_threads,
                    allowed_str,
                    cores,
                );
                if let Ok(c) = CString::new(msg) {
                    __android_log_write(4, c"Valley".as_ptr(), c.as_ptr());
                }
            }
        }
        out
    }

    fn run_once(&mut self, pcm: &[f32], vocab: Option<&[String]>) -> Result<String, Failure> {
        unsafe {
            let mut rp: RunParams = std::mem::zeroed();
            transcribe_run_params_init(&mut rp);
            rp.language = c"zh".as_ptr();
            rp.timestamps = 0;
            rp.transcript_style = STYLE_CLEAN;
            let terms: Vec<CString> = vocab
                .map(|v| v.iter().filter_map(|t| CString::new(t.as_str()).ok()).collect())
                .unwrap_or_default();
            let ptrs: Vec<*const c_char> = terms.iter().map(|t| t.as_ptr()).collect();
            if !ptrs.is_empty() {
                rp.vocabulary = ptrs.as_ptr();
                rp.n_vocabulary = ptrs.len() as c_int;
            }
            let s = transcribe_run(self.session, pcm.as_ptr(), pcm.len() as c_int, &rp);
            let cut = s == OUTPUT_TRUNCATED || s == OUTPUT_REPETITION;
            if s != 0 && !cut {
                return Err(Failure::Error(why(s)));
            }
            let t = transcribe_full_text(self.session);
            let text = if t.is_null() {
                String::new()
            } else {
                collapse_asr_loops(CStr::from_ptr(t).to_string_lossy().trim())
            };
            if cut { Err(Failure::Cut(text)) } else { Ok(text) }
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
                valley_unbind_cpu_threadpool(self.model);
                transcribe_model_free(self.model);
            }
        }
    }
}

unsafe fn why(status: c_int) -> String {
    CStr::from_ptr(transcribe_status_string(status)).to_string_lossy().into_owned()
}
