//! 推理进程：同一个 valley.exe 加 `--engine` 参数启动，独立进程装载 transcribe.dll 和识别模型。
//! 主进程整体结束它就能释放显存。
//!
//! 管道协议：
//! - 请求（stdin）：1 字节风格（1 逐字，2 去口水词）+ 4 字节小端样本数 N + 8 字节会话号 + 8 字节分段号 + N 个 f32 小端样本（16 kHz 单声道）。
//! - 回复（stdout）：一行 `@@VALLEY {json}`。原生库也可能往 stdout 打日志，所以只认带这个前缀的部分。
//! - 内置 Cohere 重复循环保护（collapse_asr_loops），根治长段无重复惩罚导致的循环幻觉（如 queenqueenqueen / typresstypress）。

use std::ffi::{c_char, c_int, c_void, CStr, CString};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

pub const MARK: &str = "@@VALLEY ";

#[derive(Clone, Copy, Debug)]
pub enum Style {
    Verbatim = 1,
    Clean = 2,
}

#[derive(Serialize, Deserialize, Debug, Default)]
pub struct Reply {
    #[serde(default)]
    pub backend: String,
    #[serde(default)]
    pub request: [u64; 2],
    #[serde(default)]
    pub ready: bool,
    #[serde(default)]
    pub ok: bool,
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub ms: u64,
    #[serde(default)]
    pub error: String,
}

/// 识别运行库和模型的位置：设置里的 asr_runtime / asr_model 优先，空着就用 runtime 里的默认值（见 config::assets_root）。
pub fn default_paths() -> (PathBuf, PathBuf) {
    let base = crate::config::assets_root().join("transcribe.cpp");
    let cfg = crate::config::get();
    let pick = |set: &str, default: PathBuf| if set.trim().is_empty() { default } else { PathBuf::from(set.trim()) };
    (
        pick(&cfg.asr_runtime, base.join("transcribe-native-windows-x86_64-cuda")),
        if cfg.asr_model.trim().is_empty() { crate::models::Model::Asr.path() } else { PathBuf::from(cfg.asr_model.trim()) },
    )
}

pub use valley_text::speech::collapse_asr_loops;

// ------------------------------------------------------------------ 推理进程这一侧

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

static BACKEND: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());
pub fn backend() -> String { BACKEND.lock().unwrap().clone() }


type LogFn = unsafe extern "C" fn(c_int, *const c_char, *mut c_void);

unsafe extern "C" fn quiet_log(_level: c_int, _text: *const c_char, _user: *mut c_void) {}

struct Asr {
    backend: String,
    _lib: libloading::Library,
    session: *mut c_void,
    run: unsafe extern "C" fn(*mut c_void, *const f32, c_int, *const RunParams) -> c_int,
    run_init: unsafe extern "C" fn(*mut RunParams),
    full_text: unsafe extern "C" fn(*mut c_void) -> *const c_char,
    status_string: unsafe extern "C" fn(c_int) -> *const c_char,
    vocab: Vec<String>,
}

impl Asr {
    unsafe fn open(runtime: &Path, model: &Path) -> Result<Self, String> {
        #[cfg(windows)]
        {
            use windows::core::HSTRING;
            use windows::Win32::System::LibraryLoader::SetDllDirectoryW;
            let _ = SetDllDirectoryW(&HSTRING::from(runtime.as_os_str()));
        }
        let lib = libloading::Library::new(runtime.join("transcribe.dll")).map_err(|e| format!("装载 transcribe.dll 失败：{e}"))?;
        macro_rules! sym {
            ($name:literal, $t:ty) => {
                *lib.get::<$t>($name).map_err(|e| format!("找不到 {}：{e}", String::from_utf8_lossy($name)))?
            };
        }
        let log_set = sym!(b"transcribe_log_set", unsafe extern "C" fn(LogFn, *mut c_void));
        let init_backends = sym!(b"transcribe_init_backends", unsafe extern "C" fn(*const c_char) -> c_int);
        let load_init = sym!(b"transcribe_model_load_params_init", unsafe extern "C" fn(*mut ModelLoadParams));
        let load_file = sym!(b"transcribe_model_load_file", unsafe extern "C" fn(*const c_char, *const ModelLoadParams, *mut *mut c_void) -> c_int);
        let session_init_params = sym!(b"transcribe_session_params_init", unsafe extern "C" fn(*mut SessionParams));
        let session_init = sym!(b"transcribe_session_init", unsafe extern "C" fn(*mut c_void, *const SessionParams, *mut *mut c_void) -> c_int);
        let status_string = sym!(b"transcribe_status_string", unsafe extern "C" fn(c_int) -> *const c_char);
        let why = |s: c_int| CStr::from_ptr(status_string(s)).to_string_lossy().into_owned();

        log_set(quiet_log, std::ptr::null_mut());
        let dir = CString::new(runtime.to_string_lossy().as_bytes()).map_err(|e| e.to_string())?;
        let s = init_backends(dir.as_ptr());
        if s != 0 {
            return Err(format!("没有可用的计算后端：{}", why(s)));
        }

        let mut lp: ModelLoadParams = std::mem::zeroed();
        load_init(&mut lp);
        lp.backend = match std::env::var("VALLEY_ASR_BACKEND").as_deref() {
            Err(_) | Ok("cuda") => 5, Ok("vulkan") => 3, Ok("cpu") => 1,
            _ => return Err("未知识别后端".into()),
        };
        let path = CString::new(model.to_string_lossy().as_bytes()).map_err(|e| e.to_string())?;
        let mut handle = std::ptr::null_mut();
        let s = load_file(path.as_ptr(), &lp, &mut handle);
        if s != 0 || handle.is_null() {
            return Err(format!("装载识别模型失败：{}", why(s)));
        }

        let mut sp: SessionParams = std::mem::zeroed();
        session_init_params(&mut sp);
        let query = sym!(b"transcribe_model_backend", unsafe extern "C" fn(*const c_void) -> *const c_char);
        let name = query(handle);
        if name.is_null() { return Err("无法确认识别后端".into()); }
        let backend = CStr::from_ptr(name).to_string_lossy().to_lowercase();
        if backend.starts_with("cpu") {
            sp.n_threads = (std::thread::available_parallelism().map_or(8, usize::from) / 2).clamp(4,8) as c_int;
            sp.kv_type = 2;
        } else { sp.n_threads = 2; }
        let mut session = std::ptr::null_mut();
        let s = session_init(handle, &sp, &mut session);
        if s != 0 || session.is_null() {
            return Err(format!("建立识别会话失败：{}", why(s)));
        }

        // 词表偏置（评测/双档模型用）：只有模型明确支持 vocabulary 时才挂上 Top-30 专名。
        let supports = lib
            .get::<unsafe extern "C" fn(*const c_void, c_int) -> bool>(b"transcribe_model_supports")
            .ok()
            .map(|f| f(handle, 7))
            .unwrap_or(false);
        let vocab: Vec<String> = if supports {
            std::env::var("VALLEY_ASR_VOCAB")
                .ok()
                .and_then(|s| serde_json::from_str(&s).ok())
                .unwrap_or_default()
        } else {
            Vec::new()
        };

        Ok(Self {
            backend,
            run: sym!(b"transcribe_run", unsafe extern "C" fn(*mut c_void, *const f32, c_int, *const RunParams) -> c_int),
            run_init: sym!(b"transcribe_run_params_init", unsafe extern "C" fn(*mut RunParams)),
            full_text: sym!(b"transcribe_full_text", unsafe extern "C" fn(*mut c_void) -> *const c_char),
            status_string,
            session,
            vocab,
            _lib: lib,
        })
    }

    fn run_once(&self, pcm: &[f32], style: c_int, vocab: Option<&[String]>) -> Result<String, String> {
        static ZH: &CStr = c"zh";
        let terms: Vec<CString> = vocab
            .map(|v| v.iter().filter_map(|t| CString::new(t.as_str()).ok()).collect())
            .unwrap_or_default();
        let ptrs: Vec<*const c_char> = terms.iter().map(|t| t.as_ptr()).collect();
        unsafe {
            let mut rp: RunParams = std::mem::zeroed();
            (self.run_init)(&mut rp);
            rp.language = ZH.as_ptr();
            rp.timestamps = 0;
            rp.transcript_style = style;
            if !ptrs.is_empty() {
                rp.vocabulary = ptrs.as_ptr();
                rp.n_vocabulary = ptrs.len() as i32;
            }
            let s = (self.run)(self.session, pcm.as_ptr(), pcm.len() as c_int, &rp);
            if s != 0 {
                return Err(CStr::from_ptr((self.status_string)(s)).to_string_lossy().into_owned());
            }
            let t = (self.full_text)(self.session);
            let raw = if t.is_null() {
                String::new()
            } else {
                CStr::from_ptr(t).to_string_lossy().trim().to_string()
            };
            Ok(collapse_asr_loops(&raw))
        }
    }

    fn transcribe(&self, pcm: &[f32], style: c_int) -> Result<String, String> {
        if self.vocab.is_empty() {
            return self.run_once(pcm, style, None);
        }
        let first = self.run_once(pcm, style, Some(&self.vocab))?;
        if !valley_text::vocab_bias::is_vocabulary_echo(&first, &self.vocab) {
            return Ok(first);
        }
        let clean = self.run_once(pcm, style, None)?;
        if !valley_text::vocab_bias::contains_any_term(&clean, &self.vocab) {
            Ok(clean)
        } else {
            Ok(first)
        }
    }
}

fn say(r: &Reply) {
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "\n{MARK}{}", serde_json::to_string(r).unwrap_or_default());
    let _ = out.flush();
}

/// `valley.exe --engine` 的入口。读到 stdin 关闭就退出。
pub fn serve(runtime: &Path, model: &Path) {
    let t0 = Instant::now();
    let asr = match unsafe { Asr::open(runtime, model) } {
        Ok(a) => a,
        Err(e) => {
            say(&Reply { error: e, ..Default::default() });
            return;
        }
    };
    // 预热：第一次推理要建 CUDA 图和缓存，放在就绪之前做掉。
    let warm: Vec<f32> = (0..16000).map(|i| ((i as f32) * 0.07).sin() * 0.001).collect();
    if let Err(error) = asr.transcribe(&warm, Style::Clean as c_int) {
        say(&Reply {error,..Default::default()});
        return;
    }
    say(&Reply { backend: asr.backend.clone(), ready: true, ok: true, ms: t0.elapsed().as_millis() as u64, ..Default::default() });

    let mut input = std::io::stdin().lock();
    let mut pcm: Vec<f32> = Vec::new();
    loop {
        let mut head = [0u8; 21];
        if input.read_exact(&mut head).is_err() {
            return;
        }
        let n = u32::from_le_bytes([head[1], head[2], head[3], head[4]]) as usize;
        let request = [
            u64::from_le_bytes(head[5..13].try_into().unwrap()),
            u64::from_le_bytes(head[13..21].try_into().unwrap()),
        ];
        pcm.resize(n, 0.0);
        // x86_64 Windows 小端架构直接按字节读入 f32 缓冲区，零二次拷贝和分配。
        #[cfg(target_endian = "little")]
        {
            let bytes = unsafe { std::slice::from_raw_parts_mut(pcm.as_mut_ptr() as *mut u8, n * 4) };
            if input.read_exact(bytes).is_err() {
                return;
            }
        }
        #[cfg(not(target_endian = "little"))]
        {
            let mut raw = vec![0u8; n * 4];
            if input.read_exact(&mut raw).is_err() {
                return;
            }
            for (dst, chunk) in pcm.iter_mut().zip(raw.chunks_exact(4)) {
                *dst = f32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
            }
        }
        let t = Instant::now();
        let mut reply = match asr.transcribe(&pcm, head[0] as c_int) {
            Ok(text) => Reply { ok: true, text, ms: t.elapsed().as_millis() as u64, ..Default::default() },
            Err(e) => Reply { error: e, ms: t.elapsed().as_millis() as u64, ..Default::default() },
        };
        pcm.fill(0.0);
        reply.request = request;
        say(&reply);
    }
}

// ------------------------------------------------------------------ 主进程这一侧

pub struct Engine {
    child: Child,
    stdin: ChildStdin,
    replies: Receiver<Reply>,
    next: Option<&'static str>,
    errors: std::sync::Arc<std::sync::Mutex<std::collections::VecDeque<String>>> ,
    failure: Option<String>,
    pub ready: bool,
}

impl Engine {
    pub fn spawn() -> Result<Self, String> {
        match std::env::var("VALLEY_ASR_BACKEND") {
            Ok(name) => Self::launch(&name,None),
            Err(_) => Self::launch("cuda",Some("vulkan")),
        }
    }

    fn launch(name:&str, next:Option<&'static str>) -> Result<Self,String> {
        BACKEND.lock().unwrap().clear();
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        #[cfg(test)]
        let exe = std::env::var_os("VALLEY_REPLAY_EXE").map(PathBuf::from).unwrap_or(exe);
        let (runtime, model) = default_paths();
        let mut cmd = Command::new(exe);
        cmd.arg("--engine")
            .arg(&runtime)
            .arg(&model)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .env("VALLEY_ASR_BACKEND",name)
            .env("VK_LOADER_LAYERS_DISABLE","~implicit~")
            .stderr(Stdio::piped());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }
        let mut child = cmd.spawn().map_err(|e| format!("启动推理进程失败：{e}"))?;
        #[cfg(windows)]
        crate::win::kill_with_us(&child);
        let errors = std::sync::Arc::new(std::sync::Mutex::new(std::collections::VecDeque::new()));
        let log = errors.clone();
        let stderr = child.stderr.take().unwrap();
        std::thread::spawn(move || {
            for line in BufReader::new(stderr).split(b'\n').map_while(Result::ok) {
                let mut lines = log.lock().unwrap();
                if lines.len()==32 {lines.pop_front();}
                lines.push_back(String::from_utf8_lossy(&line).chars().take(1024).collect());
            }
        });
        let stdin = child.stdin.take().ok_or("推理进程没有 stdin")?;
        let stdout = child.stdout.take().ok_or("推理进程没有 stdout")?;
        let (tx, rx) = mpsc::channel();
        std::thread::Builder::new()
            .name("engine-reader".into())
            .spawn(move || {
                for line in BufReader::new(stdout).lines() {
                    let Ok(line) = line else { break };
                    if let Some(i) = line.find(MARK) {
                        if let Ok(r) = serde_json::from_str::<Reply>(&line[i + MARK.len()..]) {
                            if tx.send(r).is_err() {
                                break;
                            }
                        }
                    }
                }
            })
            .map_err(|e| e.to_string())?;
        Ok(Self { next,errors,failure:None,child, stdin, replies: rx, ready: false })
    }

    /// 非阻塞检查推理进程是否已发出就绪信号（避免录音期间一直以为模型没就绪而跳过分段）。
    pub fn poll_ready(&mut self) -> bool {
        self.wait_ready(Duration::ZERO).is_ok()
    }

    pub fn wait_ready(&mut self, timeout: Duration) -> Result<u64, String> {
        let start = Instant::now();
        while !self.ready {
            if let Some(e) = &self.failure { return Err(e.clone()); }
            let budget = match self.next {
                Some("vulkan") => Duration::from_secs(20),
                Some("cpu") => Duration::from_secs(50),
                _ => timeout,
            };
            let error = match self.replies.recv_timeout(timeout.saturating_sub(start.elapsed()).min(budget)) {
                Ok(r) if r.ready => {
                    *BACKEND.lock().unwrap() = r.backend;
                    self.ready = true;
                    return Ok(r.ms)
                }
                Ok(r) => r.error,
                Err(RecvTimeoutError::Timeout) if timeout.is_zero() => return Err("识别模型还在装载".into()),
                Err(RecvTimeoutError::Timeout) => "识别模型加载超时".into(),
                Err(_) => "推理进程退出了".into(),
            };
            if let Some(next) = self.next {
                let _ = self.child.kill();
                let _ = self.child.wait();
                *self = Self::launch(next,(next=="vulkan").then_some("cpu"))?;
            } else {
                self.failure = Some(format!("{} {}",error,self.errors.lock().unwrap().iter().cloned().collect::<Vec<_>>().join("\n")));
            }
        }
        Ok(0)
    }

    pub fn transcribe(&mut self, pcm: &[f32], style: Style, request: [u64; 2]) -> Result<(String, u64), String> {
        if self.failure.is_some() || (self.ready && !self.alive()) {
            *self = Self::spawn()?;
        }
        self.wait_ready(Duration::from_secs(90))?;
        let mut head = [0u8; 21];
        head[0] = style as u8;
        head[1..5].copy_from_slice(&(pcm.len() as u32).to_le_bytes());
        head[5..13].copy_from_slice(&request[0].to_le_bytes());
        head[13..21].copy_from_slice(&request[1].to_le_bytes());
        self.stdin.write_all(&head).map_err(|e| format!("推理进程写入失败：{e}"))?;
        #[cfg(target_endian = "little")]
        {
            let bytes = unsafe { std::slice::from_raw_parts(pcm.as_ptr() as *const u8, pcm.len() * 4) };
            self.stdin
                .write_all(bytes)
                .and_then(|_| self.stdin.flush())
                .map_err(|e| format!("推理进程写入失败：{e}"))?;
        }
        #[cfg(not(target_endian = "little"))]
        {
            let mut buf = Vec::with_capacity(pcm.len() * 4);
            for s in pcm {
                buf.extend_from_slice(&s.to_le_bytes());
            }
            self.stdin
                .write_all(&buf)
                .and_then(|_| self.stdin.flush())
                .map_err(|e| format!("推理进程写入失败：{e}"))?;
        }
        let seconds = if backend().starts_with("cuda") {30} else {30 + (pcm.len() as u64 / 16000) * 3};
        let deadline = Instant::now() + Duration::from_secs(seconds);
        loop {
            match self.replies.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
                Ok(r) if r.request != request => continue,
                Ok(r) if r.ok => return Ok((r.text, r.ms)),
                Ok(r) => return Err(r.error),
                Err(err) => {
                    // A stalled child must not accept another audio buffer on its blocked stdin.
                    let _ = self.child.kill();
                    let _ = self.child.wait();
                    self.ready = false;
                    self.failure=Some("识别进程已退出".into());
                    return Err(match err {
                        RecvTimeoutError::Timeout => "识别超时",
                        RecvTimeoutError::Disconnected => "识别进程已退出",
                    }.into());
                }
            }
        }
    }

    pub fn alive(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        let _ = self.child.kill();
    }
}

#[cfg(test)]
mod tests {
    use super::collapse_asr_loops;

    #[test]
    fn collapses_cohere_repetition_loops() {
        assert_eq!(collapse_asr_loops("试试 queenqueenqueen3.8 效果"), "试试 queen3.8 效果");
        assert_eq!(collapse_asr_loops("对比 typresstypress 的体验"), "对比 typress 的体验");
        assert_eq!(collapse_asr_loops("好吧好吧好吧好吧就这样"), "好吧就这样");
        assert_eq!(collapse_asr_loops("研究研究，谢谢谢谢"), "研究研究，谢谢谢谢");
        assert_eq!(collapse_asr_loops("hello world"), "hello world");
    }
}
