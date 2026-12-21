//! 推理进程：同一个 valley.exe 加 `--engine` 参数启动，独立进程装载 transcribe.dll 和识别模型。
//! 主进程整体结束它就能释放显存。
//!
//! 管道协议：
//! - 请求（stdin）：1 字节风格（1 逐字，2 去口水词）+ 4 字节小端样本数 N + 8 字节会话号 + 8 字节分段号 + 4 字节小端热词字节数 P + P 字节 UTF-8 热词提示（供 Qwen3-ASR 等支持的模型使用，Cohere 自动忽略）+ N 个 f32 小端样本（16 kHz 单声道）。
//! - 回复（stdout）：一行 `@@VALLEY {json}`。原生库也可能往 stdout 打日志，所以只认带这个前缀的部分。
//! - 内置重复循环保护（collapse_asr_loops），防自回归识别模型在长静音或边界处循环复读。

use std::ffi::{c_char, c_int, c_void, CStr, CString};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

pub const MARK: &str = "@@VALLEY ";
const MAX_PROMPT_BYTES: usize = 1024;
const ASR_PROMPT_MAX_TERMS: usize = 45;
const ASR_PROMPT_MAX_BYTES: usize = 480;

#[derive(Clone, Copy, Debug)]
pub enum Style {
    Verbatim = 1,
    Clean = 2,
}

#[derive(Serialize, Deserialize, Debug, Default)]
pub struct Reply {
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

/// 应用层重复循环保护：
/// 1. 任何长度 2..=24 字符的连续重复 >= 3 次（如 `queenqueenqueen`、`这个这个这个这个`）立刻塌陷为 1 次；
/// 2. 长度 >= 5 的连续拉丁词无空格紧挨着重复 >= 2 次（如 `typresstypress`）塌陷为 1 次。
pub fn collapse_asr_loops(input: &str) -> String {
    let mut chars: Vec<char> = input.chars().collect();
    if chars.len() < 6 {
        return input.to_string();
    }
    // 1. 通用 3 次及以上循环塌陷（从长周期往短周期扫，先把整句/整词循环压扁）
    for period in (2..=24).rev() {
        if chars.len() < period * 3 {
            continue;
        }
        let mut out = Vec::with_capacity(chars.len());
        let mut i = 0;
        while i < chars.len() {
            if i + period * 3 <= chars.len()
                && chars[i..i + period] == chars[i + period..i + period * 2]
                && chars[i..i + period] == chars[i + period * 2..i + period * 3]
            {
                let pat = &chars[i..i + period];
                out.extend_from_slice(pat);
                let mut j = i + period;
                while j + period <= chars.len() && &chars[j..j + period] == pat {
                    j += period;
                }
                i = j;
            } else {
                out.push(chars[i]);
                i += 1;
            }
        }
        chars = out;
    }
    // 2. 拉丁字母无空格贴连重复 2 次（>= 5 字母，如 typresstypress → typress），不伤英文正常叠词
    for period in (5..=16).rev() {
        if chars.len() < period * 2 {
            continue;
        }
        let mut out = Vec::with_capacity(chars.len());
        let mut i = 0;
        while i < chars.len() {
            if i + period * 2 <= chars.len()
                && chars[i..i + period].iter().all(|c| c.is_ascii_alphabetic())
                && chars[i..i + period]
                    .iter()
                    .zip(&chars[i + period..i + period * 2])
                    .all(|(a, b)| a.eq_ignore_ascii_case(b))
            {
                let pat = &chars[i..i + period];
                out.extend_from_slice(pat);
                let mut j = i + period;
                while j + period <= chars.len()
                    && chars[j..j + period]
                        .iter()
                        .zip(pat)
                        .all(|(a, b)| a.eq_ignore_ascii_case(b))
                {
                    j += period;
                }
                i = j;
            } else {
                out.push(chars[i]);
                i += 1;
            }
        }
        chars = out;
    }
    chars.into_iter().collect()
}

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

const BACKEND_CUDA: c_int = 5;

type LogFn = unsafe extern "C" fn(c_int, *const c_char, *mut c_void);

unsafe extern "C" fn quiet_log(_level: c_int, _text: *const c_char, _user: *mut c_void) {}

struct Asr {
    _lib: libloading::Library,
    session: *mut c_void,
    run: unsafe extern "C" fn(*mut c_void, *const f32, c_int, *const RunParams) -> c_int,
    run_init: unsafe extern "C" fn(*mut RunParams),
    full_text: unsafe extern "C" fn(*mut c_void) -> *const c_char,
    status_string: unsafe extern "C" fn(c_int) -> *const c_char,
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
        lp.backend = BACKEND_CUDA;
        let path = CString::new(model.to_string_lossy().as_bytes()).map_err(|e| e.to_string())?;
        let mut handle = std::ptr::null_mut();
        let s = load_file(path.as_ptr(), &lp, &mut handle);
        if s != 0 || handle.is_null() {
            return Err(format!("装载识别模型失败：{}", why(s)));
        }

        let mut sp: SessionParams = std::mem::zeroed();
        session_init_params(&mut sp);
        sp.n_threads = 2;
        let mut session = std::ptr::null_mut();
        let s = session_init(handle, &sp, &mut session);
        if s != 0 || session.is_null() {
            return Err(format!("建立识别会话失败：{}", why(s)));
        }

        Ok(Self {
            run: sym!(b"transcribe_run", unsafe extern "C" fn(*mut c_void, *const f32, c_int, *const RunParams) -> c_int),
            run_init: sym!(b"transcribe_run_params_init", unsafe extern "C" fn(*mut RunParams)),
            full_text: sym!(b"transcribe_full_text", unsafe extern "C" fn(*mut c_void) -> *const c_char),
            status_string,
            session,
            _lib: lib,
        })
    }

    fn transcribe(&self, pcm: &[f32], style: c_int, prompt: &str) -> Result<String, String> {
        static ZH: &CStr = c"zh";
        static CHINESE: &CStr = c"Chinese";
        const ERR_UNSUPPORTED_LANGUAGE: c_int = 10;
        let prompt_c = sanitize_prompt_cstr(prompt);
        unsafe {
            let mut rp: RunParams = std::mem::zeroed();
            (self.run_init)(&mut rp);
            rp.language = ZH.as_ptr();
            rp.timestamps = 0;
            rp.transcript_style = style;
            if let Some(ref p) = prompt_c {
                rp.prompt = p.as_ptr();
            }
            let mut s = (self.run)(self.session, pcm.as_ptr(), pcm.len() as c_int, &rp);
            if s == ERR_UNSUPPORTED_LANGUAGE {
                rp.language = CHINESE.as_ptr();
                s = (self.run)(self.session, pcm.as_ptr(), pcm.len() as c_int, &rp);
            }
            if s == ERR_UNSUPPORTED_LANGUAGE {
                rp.language = std::ptr::null();
                s = (self.run)(self.session, pcm.as_ptr(), pcm.len() as c_int, &rp);
            }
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
}

fn sanitize_prompt_cstr(prompt: &str) -> Option<CString> {
    let trimmed = prompt.trim();
    if trimmed.is_empty() {
        return None;
    }
    let clean: String = trimmed.chars().filter(|&c| c != '\0' && c != '\r' && c != '\n').collect();
    if clean.is_empty() {
        None
    } else {
        CString::new(clean).ok()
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
    let _ = asr.transcribe(&warm, Style::Clean as c_int, "");
    say(&Reply { ready: true, ok: true, ms: t0.elapsed().as_millis() as u64, ..Default::default() });

    let mut input = std::io::stdin().lock();
    let mut pcm: Vec<f32> = Vec::new();
    let mut prompt_buf: Vec<u8> = Vec::new();
    loop {
        let mut head = [0u8; 25];
        if input.read_exact(&mut head).is_err() {
            return;
        }
        let n = u32::from_le_bytes([head[1], head[2], head[3], head[4]]) as usize;
        let request = [
            u64::from_le_bytes(head[5..13].try_into().unwrap()),
            u64::from_le_bytes(head[13..21].try_into().unwrap()),
        ];
        let prompt_len = u32::from_le_bytes(head[21..25].try_into().unwrap()) as usize;
        if prompt_len > MAX_PROMPT_BYTES {
            return;
        }
        prompt_buf.resize(prompt_len, 0);
        if prompt_len > 0 && input.read_exact(&mut prompt_buf).is_err() {
            return;
        }
        let prompt = String::from_utf8_lossy(&prompt_buf);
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
        let mut reply = match asr.transcribe(&pcm, head[0] as c_int, &prompt) {
            Ok(text) => Reply { ok: true, text, ms: t.elapsed().as_millis() as u64, ..Default::default() },
            Err(e) => Reply { error: e, ms: t.elapsed().as_millis() as u64, ..Default::default() },
        };
        reply.request = request;
        say(&reply);
    }
}

// ------------------------------------------------------------------ 主进程这一侧

pub struct Engine {
    child: Child,
    stdin: ChildStdin,
    replies: Receiver<Reply>,
    pub ready: bool,
}

impl Engine {
    pub fn spawn() -> Result<Self, String> {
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
            .stderr(Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }
        let mut child = cmd.spawn().map_err(|e| format!("启动推理进程失败：{e}"))?;
        #[cfg(windows)]
        crate::win::kill_with_us(&child);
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
        Ok(Self { child, stdin, replies: rx, ready: false })
    }

    /// 非阻塞检查推理进程是否已发出就绪信号（避免录音期间一直以为模型没就绪而跳过分段）。
    pub fn poll_ready(&mut self) -> bool {
        if self.ready {
            return true;
        }
        while let Ok(r) = self.replies.try_recv() {
            if r.ready {
                self.ready = true;
                return true;
            }
        }
        false
    }

    /// 等推理进程装好模型。返回装载耗时。
    pub fn wait_ready(&mut self, timeout: Duration) -> Result<u64, String> {
        if self.ready {
            return Ok(0);
        }
        match self.replies.recv_timeout(timeout) {
            Ok(r) if r.ready => {
                self.ready = true;
                Ok(r.ms)
            }
            Ok(r) => Err(if r.error.is_empty() { "推理进程没有就绪".into() } else { r.error }),
            Err(RecvTimeoutError::Timeout) => Err("识别模型还在装载".into()),
            Err(RecvTimeoutError::Disconnected) => Err("推理进程退出了".into()),
        }
    }

    pub fn transcribe(&mut self, pcm: &[f32], style: Style, request: [u64; 2]) -> Result<(String, u64), String> {
        if !self.alive() {
            *self = Self::spawn()?;
        }
        self.wait_ready(Duration::from_secs(60))?;
        let prompt = crate::dict::asr_prompt(ASR_PROMPT_MAX_TERMS, ASR_PROMPT_MAX_BYTES);
        let prompt_bytes = prompt.as_bytes();
        let prompt_len = prompt_bytes.len().min(MAX_PROMPT_BYTES);
        let mut head = [0u8; 25];
        head[0] = style as u8;
        head[1..5].copy_from_slice(&(pcm.len() as u32).to_le_bytes());
        head[5..13].copy_from_slice(&request[0].to_le_bytes());
        head[13..21].copy_from_slice(&request[1].to_le_bytes());
        head[21..25].copy_from_slice(&(prompt_len as u32).to_le_bytes());
        self.stdin.write_all(&head).map_err(|e| format!("推理进程写入失败：{e}"))?;
        if prompt_len > 0 {
            self.stdin
                .write_all(&prompt_bytes[..prompt_len])
                .map_err(|e| format!("推理进程写入失败：{e}"))?;
        }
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
        let deadline = Instant::now() + Duration::from_secs(30);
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
    use super::{collapse_asr_loops, sanitize_prompt_cstr};

    #[test]
    fn collapses_cohere_repetition_loops() {
        assert_eq!(collapse_asr_loops("试试 queenqueenqueen3.8 效果"), "试试 queen3.8 效果");
        assert_eq!(collapse_asr_loops("对比 typresstypress 的体验"), "对比 typress 的体验");
        assert_eq!(collapse_asr_loops("好吧好吧好吧好吧就这样"), "好吧就这样");
        assert_eq!(collapse_asr_loops("研究研究，谢谢谢谢"), "研究研究，谢谢谢谢");
        assert_eq!(collapse_asr_loops("hello world"), "hello world");
    }

    #[test]
    fn sanitizes_hotword_prompt_for_ffi() {
        assert!(sanitize_prompt_cstr("   ").is_none());
        let c = sanitize_prompt_cstr(" Typeless, \0MSIX\n.env ").unwrap();
        assert_eq!(c.to_str().unwrap(), "Typeless, MSIX.env");
    }
}
