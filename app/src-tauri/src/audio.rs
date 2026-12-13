//! 录音与语音预处理：
//! - 按下时打开选定输入设备（支持固定到 Relay / SoundRelay 的 VB-Cable 或按设备名匹配），松开时保留短暂尾音不切最后一字。
//! - 音频回调内增量记录 20ms 帧分贝，长口述切段检测 O(1) 零拷贝，不再每 250ms 克隆整段原始 PCM。
//! - 缓存带限重采样核（48kHz→16kHz 走定长整数倍抽取 FIR，速度提升数十倍）。
//! - 轻声语音增强管线（prepare_for_asr）：75 Hz 高通去低频嗡鸣 → 静音/纯风扇防幻觉闸门 → 语音感知自适应响度归一化 + 软拐点限幅 → 首尾 160ms 静音缓冲防吞首尾字。

mod pause;

use std::collections::HashMap;
use std::time::{Duration, Instant};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex, OnceLock};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};

/// 最近一小段的电平（0..1），给胶囊画波形条。
pub static LEVEL: AtomicU32 = AtomicU32::new(0);

pub fn level() -> f32 {
    // 取两次界面刷新之间最响的一帧。驱动暂停时不会永远留下最后的峰值。
    f32::from_bits(LEVEL.swap(0, Ordering::Relaxed))
}

fn reset_level() {
    LEVEL.store(0, Ordering::Relaxed);
}

/// 固定 dBFS 标尺，数字静音不会再把下一分钟的满格阈值拉低到 -64 dB。
fn level_of(db: f32) -> f32 {
    if !db.is_finite() { return 0.0; }
    ((db + 68.0) / 60.0).clamp(0.0, 1.0)
}

fn publish(sink: &Mutex<CaptureState>, mono: &[f32]) {
    if mono.is_empty() {
        return;
    }
    let mut capture = sink.lock().unwrap();
    capture.last_delivery = Instant::now();
    let first = capture.frame_dbs.len();
    capture.push_mono(mono);
    // 复用分段已有的 20ms RMS，无需按驱动回调长度再扫一遍音频。
    for &db in &capture.frame_dbs[first..] {
        LEVEL.fetch_max(level_of(db).to_bits(), Ordering::Relaxed);
    }
}

struct CaptureState {
    samples: Vec<f32>,
    /// samples[0] 对应的绝对采样序号。只移除已提交的完整帧。
    base: usize,
    /// 增量记录每 20ms 帧的 dBFS，切段时只检查最近 35 秒。
    frame_dbs: Vec<f32>,
    frame_len: usize,
    /// 当前尚未凑满 20ms 的能量累加器。
    acc_sq: f64,
    acc_n: usize,
    last_signal: usize,
    pause: Option<pause::Detector>,
    acc_sum: f64,
    failed: bool,
    last_delivery: Instant,
}

/// 实验项只改变解码边界，不改变 VAD、增益或输入方式。
pub(crate) fn pause_segments_enabled() -> bool {
    static ENABLED: OnceLock<bool> = OnceLock::new();
    *ENABLED.get_or_init(|| std::env::var("VALLEY_PAUSE_SEGMENTS").as_deref() == Ok("1"))
}

impl CaptureState {
    fn new(rate: u32) -> Self {
        let frame_len = (rate as usize / 50).max(1);
        Self {
            samples: Vec::with_capacity(rate as usize * 8),
            base: 0,
            frame_dbs: Vec::with_capacity(400),
            frame_len,
            acc_sq: 0.0,
            acc_n: 0,
            last_signal: 0,
            pause: None,
            acc_sum: 0.,
            failed: false,
            last_delivery: Instant::now(),
        }
    }

    fn stream_error(&mut self, kind: cpal::ErrorKind) {
        // WASAPI 会在不停止音频流的情况下报告偶发的缓冲区溢出。
        use cpal::ErrorKind::{DeviceChanged, RealtimeDenied, Xrun};
        if !matches!(kind, DeviceChanged | RealtimeDenied | Xrun) { self.failed = true; }
    }

    fn interrupted(&self, now: Instant) -> bool {
        // 检查驱动有没有交付数据，而不是有没有声音。数字静音本身不是故障。
        self.failed || now.saturating_duration_since(self.last_delivery) >= Duration::from_secs(5)
    }

    fn push_mono(&mut self, mono: &[f32]) {
        self.samples.extend_from_slice(mono);
        if self.base == 0 {
            if let Some(i) = mono.iter().rposition(|s| !quiet_sample(*s)) {
                self.last_signal = self.samples.len() - mono.len() + i + 1;
            }
        }
        for &s in mono {
            let v = s as f64;
            self.acc_sq += v * v;
            self.acc_sum += v;
            self.acc_n += 1;
            if self.acc_n >= self.frame_len {
                let rms = (self.acc_sq / self.acc_n as f64).sqrt() as f32;
                let db = 20.0 * rms.max(1e-6).log10();
                self.frame_dbs.push(db);
                if let Some(pause) = &mut self.pause {
                    let n = self.acc_n as f64;
                    // 去掉麦克风直流偏置，仅用于停顿判断，不改电平表或原始样本。
                    let power = self.acc_sq / n - (self.acc_sum / n).powi(2);
                    let level = if power.is_finite() { 10. * power.max(1e-18).log10() } else { f64::NAN };
                    pause.push(self.base / self.frame_len + self.frame_dbs.len(), level);
                }
                self.acc_sum = 0.;
                self.acc_sq = 0.0;
                self.acc_n = 0;
            }
        }
    }
}

// 预处理仅接受接近数字静音的尾巴。哪怕只有一个很轻的样本越界，也回到原音。
fn quiet_sample(s: f32) -> bool { s.abs() <= 0.0001 }

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Early {
    Eligible,
    Trial(usize),
    Off,
}

impl Early {
    pub fn invalid(self, samples: &[f32]) -> bool {
        matches!(self, Self::Trial(end) if end > samples.len() || !samples[end..].iter().copied().all(quiet_sample))
    }
}

pub(crate) enum Cut {
    Wait,
    Resume,
    Seal,
    Audio { samples: Vec<f32>, rate: u32, trial: bool },
}

impl CaptureState {
    fn release_before(&mut self, from: usize) {
        let n = from.saturating_sub(self.base);
        if n == 0 || n > self.samples.len() || n % self.frame_len != 0 { return; }
        self.samples.drain(..n);
        self.frame_dbs.drain(..n / self.frame_len);
        self.base = from;
    }

    fn cut(&self, from: usize, rate: u32, early: Early) -> Cut {
        if let Early::Trial(end) = early {
            if self.last_signal > end { return Cut::Resume; }
            // 已经进入长口述区间且试算已成功。剩余静音归入下一段，避免无限保留首段。
            return if from == end && self.frame_dbs.len() > SEGMENT_FRAMES { Cut::Seal } else { Cut::Wait };
        }
        if let Some(boundary) = self.pause.as_ref().and_then(|d| d.boundary(from / self.frame_len)) {
            let end = boundary * self.frame_len;
            if from >= self.base && end > from && end <= self.base + self.samples.len() {
                return Cut::Audio {
                    samples: self.samples[from - self.base..end - self.base].to_vec(), rate, trial: false,
                };
            }
        }
        let Some(from) = from.checked_sub(self.base) else { return Cut::Wait };
        let start = from / self.frame_len;
        let Some(dbs) = self.frame_dbs.get(start..) else { return Cut::Wait };
        // 不碰长口述的切段边界。只在第一段、至少 1.5 秒且有足够语音时尝试一次。
        if early == Early::Eligible && from == 0 && (75..350).contains(&dbs.len())
            && self.samples.len() - self.last_signal >= self.frame_len * 25
            && dbs.iter().filter(|&&db| db > -54.0).take(15).count() == 15
        {
            let end = dbs.len() * self.frame_len;
            return Cut::Audio { samples: self.samples[..end].to_vec(), rate, trial: true };
        }
        if let Some(frames) = should_cut_frames(dbs) {
            let end = ((start + frames) * self.frame_len).min(self.samples.len());
            if end > from {
                return Cut::Audio { samples: self.samples[from..end].to_vec(), rate, trial: false };
            }
        }
        Cut::Wait
    }
}

enum Cmd {
    Start {
        mic: String,
        pin_relay: bool,
        reply: Sender<Result<(String, Instant, Arc<Mutex<CaptureState>>), String>>,
    },
    /// 零拷贝检查从 `from` 起是否满足长口述停顿切段；只有真正需要切段时才返回那一段样本。
    TakeSegment {
        from: usize,
        early: Early,
        keep_raw: bool,
        reply: Sender<Cut>,
    },
    Stop(Sender<(Vec<f32>, u32, usize, bool)>),
}

pub struct Recorder {
    tx: Sender<Cmd>,
    active: Mutex<Option<Arc<Mutex<CaptureState>>>>,
}

impl Recorder {
    pub fn new() -> Self {
        let (tx, rx) = mpsc::channel::<Cmd>();
        std::thread::Builder::new()
            .name("recorder".into())
            .spawn(move || {
                let mut live: Option<(cpal::Stream, Arc<Mutex<CaptureState>>, u32)> = None;
                for cmd in rx {
                    match cmd {
                        Cmd::Start { mic, pin_relay, reply } => {
                            live = None;
                            reset_level();
                            match open(&mic, pin_relay) {
                                Ok((stream, state, rate, name)) => {
                                    let opened = Instant::now();
                                    state.lock().unwrap().last_delivery = opened;
                                    live = Some((stream, state.clone(), rate));
                                    let _ = reply.send(Ok((name, opened, state)));
                                }
                                Err(e) => {
                                    let _ = reply.send(Err(e));
                                }
                            }
                        }
                        Cmd::TakeSegment { from, early, keep_raw, reply } => {
                            let result = live.as_ref().map_or(Cut::Wait, |(_, state, rate)| {
                                let mut state = state.lock().unwrap();
                                // 只有正式段成功后 from 才推进。调试版或诊断模式保留完整原音供写盘对照。
                                if !cfg!(debug_assertions) && !keep_raw && early == Early::Off {
                                    state.release_before(from);
                                }
                                state.cut(from, *rate, early)
                            });
                            let _ = reply.send(result);
                        }
                        Cmd::Stop(reply) => {
                            if let Some((stream, state, rate)) = live.take() {
                                // 尾音已收齐。先交出锁内快照，让关闭驱动与后续处理重叠。
                                // 录音线程仍按顺序关闭旧设备后才处理下一次 Start。
                                let mut guard = state.lock().unwrap();
                                let samples = std::mem::take(&mut guard.samples);
                                let base = guard.base;
                                let interrupted = guard.interrupted(Instant::now());
                                drop(guard);
                                let _ = reply.send((samples, rate, base, interrupted));
                                drop(stream);
                            } else {
                                let _ = reply.send((Vec::new(), 16000, 0, true));
                            }
                            LEVEL.store(0f32.to_bits(), Ordering::Relaxed);
                        }
                    }
                }
            })
            .expect("recorder thread");
        Self { tx, active: Mutex::new(None) }
    }

    /// 按当前设置打开麦克风，返回实际打开的设备名。
    pub fn start(&self, cfg: &crate::config::Config) -> Result<String, String> {
        self.start_while(cfg, || ()).map(|(name, _, ())| name)
    }

    /// 录音线程打开设备期间，主控可同时钉住输入框；时间戳以真正打开为准。
    pub(crate) fn start_while<T>(
        &self, cfg: &crate::config::Config, probe: impl FnOnce() -> T,
    ) -> Result<(String, Instant, T), String> {
        let (tx, rx) = mpsc::channel();
        self.tx
            .send(Cmd::Start {
                mic: cfg.mic.clone(),
                pin_relay: cfg.pin_relay,
                reply: tx,
            })
            .map_err(|e| e.to_string())?;
        let result = probe();
        let (name, opened, state) = rx.recv().map_err(|e| e.to_string())??;
        *self.active.lock().unwrap() = Some(state);
        Ok((name, opened, result))
    }

    pub(crate) fn interrupted(&self) -> bool {
        self.active.lock().unwrap().as_ref().is_some_and(|state| {
            let mut capture = state.lock().unwrap();
            if capture.interrupted(Instant::now()) { capture.failed = true; }
            capture.failed
        })
    }

    pub(crate) fn take_segment_if_ready(&self, from: usize, early: Early, keep_raw: bool) -> Cut {
        let (tx, rx) = mpsc::channel();
        if self.tx.send(Cmd::TakeSegment { from, early, keep_raw, reply: tx }).is_err() {
            return Cut::Wait;
        }
        rx.recv().unwrap_or(Cut::Wait)
    }

    /// 停止录音，返回原采样率单声道样本及采样率。
    pub fn stop_raw(&self) -> (Vec<f32>, u32) {
        let (samples, rate, _, _) = self.stop_buffer();
        (samples, rate)
    }

    pub(crate) fn stop_buffer(&self) -> (Vec<f32>, u32, usize, bool) {
        self.active.lock().unwrap().take();
        let (tx, rx) = mpsc::channel();
        if self.tx.send(Cmd::Stop(tx)).is_err() {
            return (Vec::new(), 16000, 0, true);
        }
        rx.recv().unwrap_or((Vec::new(), 16000, 0, true))
    }

    /// 停止录音，返回 16 kHz 单声道样本。
    pub fn stop(&self) -> Vec<f32> {
        let (raw, rate) = self.stop_raw();
        resample(&raw, rate)
    }
}

fn device_label(dev: &cpal::Device) -> (String, String) {
    match dev.description() {
        Ok(desc) => {
            let name = desc.name().to_string();
            let full = match desc.manufacturer() {
                Some(m) if !m.is_empty() && !name.to_lowercase().contains(&m.to_lowercase()) => {
                    format!("{name} ({m})")
                }
                _ => name.clone(),
            };
            (name, full)
        }
        Err(_) => (String::new(), String::new()),
    }
}

fn split_label(label: &str) -> (String, String) {
    let t = label.trim();
    if let Some(open) = t.rfind('(') {
        if t.ends_with(')') && open > 0 {
            let main = t[..open].trim().to_string();
            let vendor = t[open + 1..t.len() - 1].trim().to_string();
            return (main, vendor);
        }
    }
    (t.to_string(), String::new())
}

fn match_score(target: &str, name: &str, full: &str) -> u32 {
    let t = target.trim().to_lowercase();
    if t.is_empty() {
        return 0;
    }
    let n = name.trim().to_lowercase();
    let f = full.trim().to_lowercase();
    if n == t || f == t {
        return 100;
    }
    let (tm, tv) = split_label(&t);
    let (nm, nv) = split_label(&n);
    if !tm.is_empty() && nm == tm && !tv.is_empty() && (nv.contains(&tv) || f.contains(&tv)) {
        return 90;
    }
    if f.contains(&t) || (t.contains(&n) && !n.is_empty()) {
        return 75;
    }
    if !tm.is_empty() && (nm == tm || n.contains(&tm)) {
        return 60;
    }
    0
}

fn pick_device(host: &cpal::Host, mic: &str, pin_relay: bool) -> Result<(cpal::Device, String), String> {
    let mut devices: Vec<(cpal::Device, String, String)> = Vec::new();
    // 系统默认且不锁 Relay 时，直接取默认设备，不逐个访问其他驱动。
    if pin_relay || !mic.trim().is_empty() {
        if let Ok(iter) = host.input_devices() {
            for d in iter {
                let (name, full) = device_label(&d);
                if pin_relay && (name.to_lowercase().contains("relay") || full.to_lowercase().contains("relay")) {
                    return Ok((d, if name.is_empty() { full } else { name }));
                }
                devices.push((d, name, full));
            }
        }
    }

    // 保留优先级：Relay > VB-Audio CABLE Output > 指定设备 > 默认设备。
    if pin_relay {
        if let Some(idx) = devices
            .iter()
            .position(|(_, n, f)| n.to_lowercase().contains("cable output") || f.to_lowercase().contains("cable output"))
        {
            let (d, n, f) = devices.swap_remove(idx);
            return Ok((d, if n.is_empty() { f } else { n }));
        }
    }

    // 2. 按设置里选的设备名匹配。
    if !mic.trim().is_empty() {
        if let Some((idx, score)) = devices
            .iter()
            .enumerate()
            .map(|(i, (_, n, f))| (i, match_score(mic, n, f)))
            .max_by_key(|&(_, s)| s)
        {
            if score >= 60 {
                let (d, n, f) = devices.swap_remove(idx);
                return Ok((d, if n.is_empty() { f } else { n }));
            }
        }
    }

    // 3. 回退系统默认输入设备。
    let dev = host.default_input_device().ok_or("没有可用的麦克风")?;
    let (n, f) = device_label(&dev);
    let label = if !n.is_empty() {
        n
    } else if !f.is_empty() {
        f
    } else {
        "系统默认".into()
    };
    Ok((dev, label))
}

fn open(mic: &str, pin_relay: bool) -> Result<(cpal::Stream, Arc<Mutex<CaptureState>>, u32, String), String> {
    let host = cpal::default_host();
    let (device, chosen_name) = pick_device(&host, mic, pin_relay)?;
    let config = device.default_input_config().map_err(|e| format!("读不到麦克风格式：{e}"))?;
    let rate = config.sample_rate() as u32;
    let channels = config.channels() as usize;
    let mut capture = CaptureState::new(rate);
    if pause_segments_enabled() { capture.pause = Some(Default::default()); }
    let state = Arc::new(Mutex::new(capture));
    let sink = state.clone();
    let errors = state.clone();
    let err = move |e: cpal::Error| errors.lock().unwrap().stream_error(e.kind());

    fn push(mono: &mut Vec<f32>, sink: &Mutex<CaptureState>, channels: usize, frames: impl Iterator<Item = f32>) {
        mono.clear();
        if channels == 1 {
            mono.extend(frames);
        } else {
            let inv = 1.0 / channels as f32;
            let mut acc = 0.0f32;
            let mut c = 0usize;
            for s in frames {
                acc += s;
                c += 1;
                if c == channels {
                    mono.push(acc * inv);
                    acc = 0.0;
                    c = 0;
                }
            }
        }
        publish(sink, mono);
    }

    let cfg: cpal::StreamConfig = config.clone().into();
    // 分配一次，后续回调复用。单声道浮点设备直接借用驱动提供的切片。
    let mut mono = Vec::with_capacity(rate as usize / 25);
    let stream = match config.sample_format() {
        cpal::SampleFormat::F32 if channels == 1 => device.build_input_stream(cfg, move |d: &[f32], _: &_| publish(&sink, d), err, None),
        cpal::SampleFormat::F32 => device.build_input_stream(cfg, move |d: &[f32], _: &_| push(&mut mono, &sink, channels, d.iter().copied()), err, None),
        cpal::SampleFormat::I16 => device.build_input_stream(cfg, move |d: &[i16], _: &_| push(&mut mono, &sink, channels, d.iter().map(|&s| s as f32 / 32768.0)), err, None),
        cpal::SampleFormat::I32 => device.build_input_stream(cfg, move |d: &[i32], _: &_| push(&mut mono, &sink, channels, d.iter().map(|&s| s as f32 / 2147483648.0)), err, None),
        cpal::SampleFormat::U16 => device.build_input_stream(cfg, move |d: &[u16], _: &_| push(&mut mono, &sink, channels, d.iter().map(|&s| (s as f32 - 32768.0) / 32768.0)), err, None),
        f => return Err(format!("不支持的采样格式：{f:?}")),
    }
    .map_err(|e| format!("打不开麦克风：{e}"))?;
    stream.play().map_err(|e| format!("麦克风启动失败：{e}"))?;
    Ok((stream, state, rate, chosen_name))
}

// ------------------------------------------------------------------ 长口述停顿切段

pub(crate) const SEGMENT_SECONDS: usize = 35;
const SEGMENT_FRAMES: usize = SEGMENT_SECONDS * 50;

/// 超过 35 秒才回看最近 10 秒。23 个连续 20ms 低能量帧才算停顿，
/// 选最近一次停顿的中点，留给两边各至少 220ms。没有停顿就继续等。
pub fn should_cut_frames(dbs: &[f32]) -> Option<usize> {
    const PAUSE: usize = 23;
    let n = dbs.len();
    if n <= SEGMENT_FRAMES { return None; }
    let mut sorted = dbs[n - SEGMENT_FRAMES..].to_vec();
    sorted.sort_unstable_by(f32::total_cmp);
    let voice = sorted[SEGMENT_FRAMES * 9 / 10];
    let mut floor = sorted[SEGMENT_FRAMES / 10];
    // 连续说话时，唯一的停顿可能连总长的 2% 都不到。
    if voice - floor < 6.0 { floor = sorted[PAUSE - 1]; }
    if voice - floor < 6.0 && voice > -80.0 { return None; }
    let threshold = (floor + ((voice - floor) * 0.25).min(5.0)).max(-80.0);
    let mut end = n;
    for i in (n - 500..n).rev() {
        if dbs[i] > threshold {
            end = i;
        } else if end - i >= PAUSE {
            let start = dbs[n - 500..i].iter().rposition(|&v| v > threshold)
                .map_or(n - 500, |j| n - 500 + j + 1);
            return Some((start + end) / 2);
        }
    }
    None
}

/// 兼容单测和外部调用：直接从原始样本检测切段点。
pub fn should_cut_segment(raw: &[f32], rate: u32) -> Option<usize> {
    if rate == 0 {
        return None;
    }
    let frame_len = (rate as usize / 50).max(1);
    let n_frames = raw.len() / frame_len;
    let mut dbs = Vec::with_capacity(n_frames);
    for i in 0..n_frames {
        let f = &raw[i * frame_len..(i + 1) * frame_len];
        let rms = (f.iter().map(|x| x * x).sum::<f32>() / f.len() as f32).sqrt();
        dbs.push(20.0 * rms.max(1e-6).log10());
    }
    should_cut_frames(&dbs).map(|cf| (cf * frame_len).min(raw.len()))
}

// ------------------------------------------------------------------ 缓存带限重采样

enum CachedKernel {
    /// 精确整数倍抽取（如 48kHz→16kHz 抽取 3 倍，32kHz→16kHz 抽取 2 倍）：单表定长 f32 FIR，零查表开销。
    IntegerDecim { factor: usize, half: usize, taps: Vec<f32> },
    /// 通用采样率（如 44.1kHz→16kHz）：缓存的 Blackman 窗 sinc 查找表。
    General { ratio: f64, half: f64, steps: f64, table: Vec<f32>, phases: Vec<Phase> },
}

struct Phase {
    offset: isize,
    taps: Vec<f32>,
    sum: f32,
}

fn get_kernel(from: u32) -> Arc<CachedKernel> {
    static CACHE: OnceLock<Mutex<HashMap<u32, Arc<CachedKernel>>>> = OnceLock::new();
    let map = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Some(k) = map.lock().unwrap().get(&from) {
        return k.clone();
    }
    let built = Arc::new(build_kernel(from));
    map.lock().unwrap().insert(from, built.clone());
    built
}

fn build_kernel(from: u32) -> CachedKernel {
    const TO: f64 = 16000.0;
    let ratio = from as f64 / TO;
    let cutoff = (7600.0 / from as f64).min(0.5);
    if from > 16000 && from % 16000 == 0 {
        let factor = (from / 16000) as usize;
        let half = 12 * factor;
        let mut taps = Vec::with_capacity(2 * half + 1);
        let mut sum = 0.0f64;
        for j in 0..=(2 * half) {
            let t = j as f64 - half as f64;
            let a = 2.0 * cutoff * t;
            let sinc = if a.abs() < 1e-9 {
                1.0
            } else {
                (std::f64::consts::PI * a).sin() / (std::f64::consts::PI * a)
            };
            let w = t / half as f64;
            let v = sinc * (0.42 + 0.5 * (std::f64::consts::PI * w).cos() + 0.08 * (2.0 * std::f64::consts::PI * w).cos());
            taps.push(v as f32);
            sum += v;
        }
        if sum.abs() > 1e-9 {
            let inv = (1.0 / sum) as f32;
            for v in &mut taps {
                *v *= inv;
            }
        }
        return CachedKernel::IntegerDecim { factor, half, taps };
    }

    let half = 12.0 * ratio.max(1.0);
    const STEPS: f64 = 128.0;
    let len = (2.0 * half * STEPS).ceil() as usize + 1;
    let table: Vec<f32> = (0..len)
        .map(|j| {
            let t = j as f64 / STEPS - half;
            let a = 2.0 * cutoff * t;
            let sinc = if a.abs() < 1e-9 {
                1.0
            } else {
                (std::f64::consts::PI * a).sin() / (std::f64::consts::PI * a)
            };
            let w = (t / half).clamp(-1.0, 1.0);
            (sinc * (0.42 + 0.5 * (std::f64::consts::PI * w).cos() + 0.08 * (2.0 * std::f64::consts::PI * w).cos())) as f32
        })
        .collect();
    // 44.1k → 16k 每 441 个输入样本恰好重复 160 个相位。沿用原查表舍入和累加顺序。
    let mut phases = Vec::new();
    if from == 44100 {
        for i in 0..160 {
            let p = i as f64 * ratio;
            let offset = (p - half).ceil() as isize;
            let taps: Vec<_> = (offset..=(p + half).floor() as isize)
                .map(|n| table[(((n as f64 - p) + half) * STEPS).round() as usize])
                .collect();
            phases.push(Phase { offset, sum: taps.iter().sum(), taps });
        }
    }
    CachedKernel::General { ratio, half, steps: STEPS, table, phases }
}

/// 带限插值重采样到 16 kHz（核函数按采样率缓存，48kHz→16kHz 走高速整数抽取 FIR）。
pub fn resample(x: &[f32], from: u32) -> Vec<f32> {
    if from == 16000 || x.is_empty() {
        return x.to_vec();
    }
    let kernel = get_kernel(from);
    match &*kernel {
        CachedKernel::IntegerDecim { factor, half, taps } => {
            let factor = *factor;
            let half = *half;
            let n_out = x.len() / factor;
            let mut y = Vec::with_capacity(n_out);
            let xlen = x.len();
            let mut i = 0;
            while i < n_out {
                let center = i * factor;
                // 48kHz 的 73 抽头滤波器。并行累加四个相邻输出，不改变单个输出的浮点运算顺序。
                const TAPS_48K: usize = 73;
                if factor == 3 && taps.len() == TAPS_48K && center >= half && center + half + 9 < xlen {
                    let frame = &x[center - half..][..TAPS_48K + 9];
                    let mut sums = [0.0f32; 4];
                    for (j, &w) in taps[..TAPS_48K].iter().enumerate() {
                        sums[0] += frame[j] * w;
                        sums[1] += frame[j + 3] * w;
                        sums[2] += frame[j + 6] * w;
                        sums[3] += frame[j + 9] * w;
                    }
                    y.extend_from_slice(&sums);
                    i += 4;
                    continue;
                }
                i += 1;
                if center >= half && center + half < xlen {
                    let slice = &x[center - half..=center + half];
                    let mut acc = 0.0f32;
                    for (s, w) in slice.iter().zip(taps.iter()) {
                        acc += s * w;
                    }
                    y.push(acc);
                } else {
                    let lo = center.saturating_sub(half);
                    let hi = (center + half).min(xlen - 1);
                    let mut acc = 0.0f32;
                    let mut wsum = 0.0f32;
                    for n in lo..=hi {
                        let w = taps[n + half - center];
                        acc += x[n] * w;
                        wsum += w;
                    }
                    y.push(if wsum.abs() > 1e-6 { acc / wsum } else { 0.0 });
                }
            }
            y
        }
        CachedKernel::General { ratio, half, steps, table, phases } => {
            let n_out = (x.len() as f64 / *ratio) as usize;
            let mut y = Vec::with_capacity(n_out);
            let max_idx = table.len() - 1;
            for i in 0..n_out {
                if !phases.is_empty() {
                    let phase = &phases[i % 160];
                    let start = (i / 160 * 441) as isize + phase.offset;
                    // 边界窗口仍按实际可用样本重新归一化。
                    if start >= 0 && start as usize + phase.taps.len() <= x.len() {
                        let window = &x[start as usize..][..phase.taps.len()];
                        let acc: f32 = window.iter().zip(&phase.taps).map(|(s, w)| s * w).sum();
                        y.push(acc / phase.sum);
                        continue;
                    }
                }
                let p = i as f64 * *ratio;
                let lo = ((p - *half).ceil().max(0.0)) as usize;
                let hi = ((p + *half).floor() as usize).min(x.len() - 1);
                let (mut acc, mut wsum) = (0.0f32, 0.0f32);
                for n in lo..=hi {
                    let idx = ((((n as f64 - p) + *half) * *steps).round() as isize).clamp(0, max_idx as isize) as usize;
                    let k = table[idx];
                    acc += x[n] * k;
                    wsum += k;
                }
                y.push(if wsum.abs() > 1e-6 { acc / wsum } else { 0.0 });
            }
            y
        }
    }
}

// ------------------------------------------------------------------ 轻声语音增强管线（16 kHz）

#[derive(Debug, Clone)]
pub struct PreparedAudio {
    pub pcm: Vec<f32>,
    pub gain_db: f32,
    pub speech_db: f32,
    pub floor_db: f32,
}

/// 二阶 Butterworth 高通滤波器（fc = 75 Hz @ 16 kHz）：
/// 滤除直流偏置、50/60 Hz 电流声、桌面震动、喷麦低频冲击和风扇低频嗡鸣，完全保留人声基频与轻声辅音细节。
fn highpass_75hz(pcm: &[f32], out: &mut Vec<f32>) {
    // 1. 先扣全局 DC 均值，避免滤波器起振瞬态
    let mean = (pcm.iter().map(|&x| x as f64).sum::<f64>() / pcm.len() as f64) as f32;
    // 2. 二阶 Butterworth 高通 (fc=75Hz, fs=16000Hz, Q=1/sqrt(2))
    let w0 = 2.0 * std::f64::consts::PI * 75.0 / 16000.0;
    let cos_w0 = w0.cos();
    let alpha = w0.sin() / std::f64::consts::SQRT_2;
    let a0 = 1.0 + alpha;
    let b0 = ((1.0 + cos_w0) * 0.5 / a0) as f32;
    let b1 = (-(1.0 + cos_w0) / a0) as f32;
    let b2 = b0;
    let a1 = (-2.0 * cos_w0 / a0) as f32;
    let a2 = ((1.0 - alpha) / a0) as f32;

    let (mut x1, mut x2, mut y1, mut y2) = (0.0f32, 0.0f32, 0.0f32, 0.0f32);
    for &raw in pcm {
        let x0 = raw - mean;
        let y0 = b0 * x0 + b1 * x1 + b2 * x2 - a1 * y1 - a2 * y2;
        x2 = x1;
        x1 = x0;
        y2 = y1;
        y1 = y0;
        out.push(y0);
    }
}

/// 软拐点透明限幅器：|x| <= 0.82 完全线性无失真，高于 0.82 平滑压缩到 0.98 以内，防爆音削波。
#[inline]
fn soft_limit(x: f32) -> f32 {
    const KNEE: f32 = 0.82;
    const HEADROOM: f32 = 0.16; // 0.82 + 0.16 = 0.98
    let a = x.abs();
    if a <= KNEE {
        x
    } else {
        x.signum() * (KNEE + HEADROOM * ((a - KNEE) / HEADROOM).tanh())
    }
}

/// 把 16 kHz 单声道语音整理到 Cohere 最佳声学工作区，专门解决轻声说话漏字与同音混淆：
/// 1. 75 Hz 高通去低频噪声与直流；
/// 2. 静音/纯平稳风扇噪声防幻觉闸门（返回 None 表示无有效语音）；
/// 3. 语音感知自适应响度归一化（目标 -18 dBFS，最高 +28 dB，保留底噪限制）+ 软拐点限幅；
/// 4. 首尾 160 ms 静音缓冲（含 8 ms 微淡入淡出防脉冲），显著改善 Conformer 句首/句尾辅音识别。
pub fn prepare_for_asr(pcm_16k: &[f32]) -> Option<PreparedAudio> {
    if pcm_16k.len() < 1600 {
        return None;
    }
    // 在最终送给识别器的缓冲区内处理，头尾各留 160ms。
    const PAD: usize = 2560;
    let mut padded = Vec::with_capacity(pcm_16k.len() + PAD * 2);
    padded.resize(PAD, 0.0);
    highpass_75hz(pcm_16k, &mut padded);
    let clean = &mut padded[PAD..];

    // 20 ms = 320 样本一帧
    const FRAME: usize = 320;
    let n_frames = clean.len() / FRAME;
    if n_frames == 0 {
        return None;
    }
    let mut dbs = Vec::with_capacity(n_frames);
    let mut peak = 0.0f32;
    for i in 0..n_frames {
        let f = &clean[i * FRAME..(i + 1) * FRAME];
        let mut sq = 0.0f32;
        for &s in f {
            peak = peak.max(s.abs());
            sq += s * s;
        }
        let rms = (sq / FRAME as f32).sqrt();
        dbs.push(20.0 * rms.max(1e-6).log10());
    }

    let mut sorted = dbs;
    sorted.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let floor_db = sorted[((sorted.len() - 1) as f64 * 0.15).round() as usize];
    let p90_db = sorted[((sorted.len() - 1) as f64 * 0.90).round() as usize];

    // 静音与极低平坦底噪防幻觉闸门（轻声哪怕 -48 dBFS，只要比底噪高 6 dB 以上绝不误杀）
    if peak < 0.0006 {
        return None;
    }
    if p90_db < -54.0 && (p90_db - floor_db) < 3.5 {
        return None;
    }

    // 估算有效人声电平：优先取高出底噪 5 dB 的有声帧；若全段都在轻声说话则取能量最高的 35% 帧。
    let first = sorted.partition_point(|&d| d <= floor_db + 5.0);
    let start = if sorted.len() - first < 3 { sorted.len() * 65 / 100 } else { first };
    let active = &sorted[start..];
    let speech_db = active[active.len() * 60 / 100];

    // 目标人声 RMS -18 dBFS；只对偏轻声音提升，正常音量（>= -18 dBFS）不动；
    // 同时限制底噪抬升后不超过 -34 dBFS（底噪较高环境仍保证至少 6 dB 轻声补偿余量）。
    const TARGET_DB: f32 = -18.0;
    const MAX_GAIN_DB: f32 = 28.0;
    let raw_need = (TARGET_DB - speech_db).clamp(0.0, MAX_GAIN_DB);
    let noise_cap = (-34.0 - floor_db).clamp(6.0, MAX_GAIN_DB);
    let gain_db = if raw_need > 1.0 { raw_need.min(noise_cap) } else { 0.0 };

    if gain_db > 0.1 {
        let gain = 10.0f32.powf(gain_db / 20.0);
        for s in clean.iter_mut() {
            *s = soft_limit(*s * gain);
        }
    } else if peak > 0.98 {
        for s in clean.iter_mut() {
            *s = soft_limit(*s);
        }
    }

    // 首尾 8ms 微淡入淡出，消除截断爆点
    let fade = 128.min(clean.len() / 4);
    for i in 0..fade {
        let w = i as f32 / fade as f32;
        clean[i] *= w;
        let tail = clean.len() - 1 - i;
        clean[tail] *= w;
    }

    // 首尾各补 160 ms（2560 样本）静音缓冲，给 Conformer 编码器留出边界上下文
    padded.resize(padded.len() + PAD, 0.0);

    Some(PreparedAudio {
        pcm: padded,
        gain_db,
        speech_db,
        floor_db,
    })
}

/// Look at the original waveform too. A quiet but varying syllable should
/// survive the high-pass gate, while digital silence and flat noise stay silent.
pub fn possible_speech(raw: &[f32]) -> bool {
    let mut min = f32::INFINITY;
    let mut max = 0f32;
    let mut active = 0;
    for frame in raw.chunks(320) {
        let mean = frame.iter().sum::<f32>() / frame.len() as f32;
        let power = frame.iter().map(|s| (s - mean).powi(2)).sum::<f32>() / frame.len() as f32;
        min = min.min(power);
        max = max.max(power);
        if power > 1e-8 { active += 1; }
    }
    active > 0 && (max > 1e-5 || max > 3.0 * min || raw.len() < 1600)
}

#[cfg(test)]
mod tests {
    use super::{match_score, prepare_for_asr, resample, should_cut_segment};

    #[test]
    fn interruption_watches_driver_delivery_not_voice_activity() {
        use super::{CaptureState, Duration};
        use cpal::ErrorKind;
        let mut state = CaptureState::new(16000);
        let t = state.last_delivery;
        state.push_mono(&[0.; 320]);
        for warning in [ErrorKind::DeviceChanged, ErrorKind::Xrun, ErrorKind::RealtimeDenied] {
            state.stream_error(warning);
            assert!(!state.interrupted(t + Duration::from_millis(4999)));
        }
        assert!(state.interrupted(t + Duration::from_secs(5)));
        state.last_delivery = t + Duration::from_secs(5);
        assert!(!state.interrupted(t + Duration::from_secs(6)));
        state.stream_error(ErrorKind::DeviceNotAvailable);
        assert!(state.interrupted(t + Duration::from_secs(6)));
        assert_eq!(state.samples.len(), 320);
    }

    #[test]
    fn adaptive_cuts_reassemble_exactly_with_bias_quiet_speech_and_odd_chunks() {
        use super::{CaptureState, Cut, Early};
        for rate in [16000, 44100, 48000] {
            let frame = rate as usize / 50;
            let mut adaptive = CaptureState::new(rate);
            adaptive.pause = Some(Default::default());
            let mut original = CaptureState::new(rate);
            let mut pcm = Vec::new();
            // 两段 5s 正常语音 + 1s 轻声 + 700ms 停顿，带 0.08 直流偏置。
            for _ in 0..2 {
                for (frames, amplitude) in [(250, 0.04), (50, 0.001), (35, 0.)] {
                    pcm.extend((0..frames * frame).map(|i| {
                        0.08 + amplitude * (std::f32::consts::TAU * 450. * i as f32 / rate as f32).sin()
                    }));
                }
            }
            pcm.extend([0.002; 103]);
            let mut recovered = Vec::new();
            let mut cuts = Vec::new();
            for chunk in pcm.chunks(373) {
                adaptive.push_mono(chunk);
                original.push_mono(chunk);
                let from = recovered.len();
                if let Cut::Audio { samples, trial: false, .. } = adaptive.cut(from, rate, Early::Off) {
                    // 未确认时不提前释放。回放或识别失败时能重新取得完整区间。
                    assert!(matches!(adaptive.cut(from, rate, Early::Off),
                        Cut::Audio { samples: retry, .. } if retry == samples));
                    recovered.extend(samples);
                    cuts.push(recovered.len() / frame);
                    adaptive.release_before(recovered.len());
                }
            }
            assert_eq!(cuts, [316, 651]);
            assert_eq!(adaptive.acc_n, 103);
            recovered.extend(&adaptive.samples);
            assert_eq!(recovered, pcm);
            assert!(matches!(original.cut(0, rate, Early::Off), Cut::Wait));
            assert_eq!(original.samples, pcm);
        }
    }

    #[test]
    fn long_capture_retains_uncommitted_samples_and_partial_frames() {
        use super::{CaptureState, Cut, Early};
        let mut state = CaptureState::new(48000);
        let chunk: Vec<f32> = (0..9600).map(|i| (i % 181) as f32 / 200.).collect();
        let mut from = 0;
        let mut peak = 0;
        let mut segments = 0;
        state.push_mono(&[0.01; 103]);
        for tick in 1..=1500 {
            if tick % 150 < 4 {
                state.push_mono(&[0.; 9600]);
            } else {
                state.push_mono(&chunk);
            }
            peak = peak.max(state.samples.len());
            assert_eq!(state.base + state.samples.len(), tick * chunk.len() + 103);
            assert_eq!(state.acc_n, 103);
            if let Cut::Audio { samples, trial: false, .. } = state.cut(from, 48000, Early::Off) {
                segments += 1;
                let n = samples.len();
                assert_eq!(&samples, &state.samples[..n]);
                // 模拟失败：游标不动，重复请求仍能拿到完整待识别段。
                state.release_before(from);
                assert_eq!(state.samples[..n], samples);
                let tail = state.samples[n..].to_vec();
                from += n;
                state.release_before(from);
                assert_eq!(state.samples, tail);
                assert_eq!(state.frame_dbs.len(), tail.len() / state.frame_len);
            }
        }
        assert_eq!(segments, 9);
        assert!(peak <= 36 * 48000);
        assert_eq!(state.base + state.samples.len(), 300 * 48000 + 103);
        println!("300s 48kHz segments={segments} peak_retained_samples={peak} capacity={}", state.samples.capacity());
    }

    #[test]
    fn trial_seals_only_after_success_when_still_quiet() {
        use super::{CaptureState, Cut, Early};
        let mut s = CaptureState::new(16000);
        s.push_mono(&vec![0.03; 16000]);
        s.push_mono(&vec![0.; 8100]);
        let Cut::Audio { samples, trial: true, .. } = s.cut(0, 16000, Early::Eligible) else { panic!() };
        let end = samples.len();
        assert_eq!(end % s.frame_len, 0);
        s.push_mono(&vec![0.; 6 * 16000]);
        assert!(matches!(s.cut(end, 16000, Early::Trial(end)), Cut::Wait));
        s.push_mono(&vec![0.; 28 * 16000]);
        assert!(matches!(s.cut(0, 16000, Early::Trial(end)), Cut::Wait));
        assert!(matches!(s.cut(end, 16000, Early::Trial(end)), Cut::Seal));
        s.release_before(end);
        assert_eq!(s.base, end);
        assert_eq!(s.samples.len(), 568100 - end);
    }

    #[test]
    fn trial_requires_a_real_pause_and_invalidates_on_a_single_late_sample() {
        use super::{CaptureState, Cut, Early};
        for rate in [16000, 44100, 48000] {
            let mut s = CaptureState::new(rate);
            let count = rate as usize;
            s.push_mono(&vec![0.0; count * 2]);
            assert!(matches!(s.cut(0, rate, Early::Eligible), Cut::Wait));
            s.push_mono(&vec![0.01; count]);
            s.push_mono(&vec![0.; count / 2 - 1]);
            assert!(matches!(s.cut(0, rate, Early::Eligible), Cut::Wait));
            s.push_mono(&[0.]);
            assert!(matches!(s.cut(0, rate, Early::Off), Cut::Wait));
            let Cut::Audio { samples, trial: true, .. } = s.cut(0, rate, Early::Eligible) else { panic!("missing trial") };
            let early = Early::Trial(samples.len());
            s.push_mono(&[0.; 250]);
            assert!(!early.invalid(&s.samples));
            assert!(matches!(s.cut(0, rate, early), Cut::Wait));
            s.push_mono(&[0.00011]);
            assert!(early.invalid(&s.samples));
            assert!(matches!(s.cut(0, rate, early), Cut::Resume));
            assert!(matches!(s.cut(0, rate, Early::Off), Cut::Wait));
        }
    }

    // 可选的 16kHz 单声道 f32le 离线片段，约定每条至少 1 秒。
    #[test]
    #[ignore = "VALLEY_PERF_FIXTURES 指向离线 f32le 样本目录"]
    fn replay_pauses_without_a_microphone() {
        use super::{CaptureState, Cut, Early};
        let root = std::env::var_os("VALLEY_PERF_FIXTURES").expect("set VALLEY_PERF_FIXTURES");
        let (mut total, mut trials) = (0, 0);
        for file in std::fs::read_dir(root).unwrap() {
            let path = file.unwrap().path();
            if path.extension().and_then(|x| x.to_str()) != Some("f32") { continue; }
            let bytes = std::fs::read(path).unwrap();
            let pcm: Vec<f32> = bytes.chunks_exact(4)
                .map(|b| f32::from_le_bytes(b.try_into().unwrap())).collect();
            assert!(pcm.len() >= 16000);
            let mut state = CaptureState::new(16000);
            let n = pcm.len().min(80000);
            for chunk in pcm[..n].chunks(173) { state.push_mono(chunk); }
            state.push_mono(&[0.; 8000]);
            total += 1;
            if let Cut::Audio { samples, trial: true, .. } = state.cut(0, 16000, Early::Eligible) {
                let early = Early::Trial(samples.len());
                assert_eq!(samples[..n], pcm[..n]);
                state.push_mono(&[0.; 1120]);
                assert!(!early.invalid(&state.samples));
                state.push_mono(&pcm[..n]);
                assert!(early.invalid(&state.samples));
                assert!(matches!(state.cut(0, 16000, early), Cut::Resume));
                assert_eq!(state.samples[n + 9120..], pcm[..n]);
                trials += 1;
            }
        }
        println!("offline clips={total}, pause trials={trials}, resumed speech invalidations={trials}");
        assert!(trials > 0);
    }

    #[test]
    #[ignore = "仅在显式提供山谷诊断 WAV 和正式版路径时运行，向终端打印转写"]
    fn replay_dictation() {
        use crate::{context, dict, engine, polish, text};
        use std::sync::atomic::AtomicBool;
        let Some(wav) = std::env::var_os("VALLEY_REPLAY_WAV") else { return };
        assert!(std::env::var_os("VALLEY_REPLAY_EXE").is_some());
        let bytes = std::fs::read(wav).unwrap();
        assert_eq!(&bytes[..4], b"RIFF");
        assert_eq!(&bytes[22..28], &[1, 0, 128, 62, 0, 0]);
        assert_eq!(&bytes[34..40], b"\x10\0data");
        if let Some(dir) = std::env::var_os("VALLEY_REPLAY_DICTIONARY") {
            crate::config::init(dir.into());
        }
        dict::init();
        let mut engine = engine::Engine::spawn().unwrap();
        let mut state = super::CaptureState::new(16000);
        let mut parts = vec![];
        for chunk in bytes[44..].chunks(6400) {
            let pcm: Vec<_> = chunk.chunks_exact(2)
                .map(|s| i16::from_le_bytes([s[0], s[1]]) as f32 / 32768.).collect();
            state.push_mono(&pcm);
            if let super::Cut::Audio { samples, .. } = state.cut(state.base, 16000, super::Early::Off) {
                state.release_before(state.base + samples.len());
                parts.push(samples);
            }
        }
        parts.push(state.samples);
        let mut transcripts = vec![];
        let mut cursor = 0;
        for samples in parts {
            let start = cursor;
            cursor += samples.len();
            if let Some(piece) = crate::decode_piece(&samples, |pcm| {
                engine.transcribe(pcm, engine::Style::Verbatim, [1, start as u64])
            }).unwrap() {
                println!("{:.2}..{:.2}s +{:.1}dB {}ms {}", start as f32 / 16000.,
                         cursor as f32 / 16000., piece.gain_db, piece.ms, piece.text);
                transcripts.push(dict::apply(&text::normalize(&piece.text)));
            }
        }
        assert_eq!(cursor * 2, bytes.len() - 44);
        assert!(!transcripts.is_empty());
        drop(engine);
        let local = polish::LocalPolisher::new(std::env::temp_dir().join("valley-replay"), |_| {});
        local.sync_mode("tidy");
        let mut ctx = context::TidyContext::default();
        if let Ok(hints) = std::env::var("VALLEY_REPLAY_HINTS") {
            ctx.screen.set(context::extract(&hints)).unwrap();
        }
        for (chunk, hits) in transcripts {
            let terms = dict::candidates_for(&chunk, 12);
            let result = polish::run_tidy(&local, &chunk, &hits, &terms, &AtomicBool::new(false), &mut ctx);
            assert!(result.note.is_empty(), "{}", result.note);
            println!("guard={:?} {}", result.guard_reasons, result.text);
        }
    }

    #[test]
    fn device_name_matching() {
        assert_eq!(match_score("麦克风阵列 (Example Audio)", "麦克风阵列 (Example Audio)", "麦克风阵列 (Example Audio)"), 100);
        assert!(match_score("麦克风阵列 (Example Audio)", "麦克风阵列", "麦克风阵列 (Example Audio)") >= 90);
        assert!(match_score("SoundRelay Audio (Relay)", "SoundRelay Audio", "SoundRelay Audio (Relay)") >= 90);
        assert_eq!(match_score("别的麦克风", "麦克风阵列 (Example Audio)", "麦克风阵列 (Example Audio)"), 0);
    }

    #[test]
    fn segmentation_waits_for_a_long_contiguous_pause() {
        let rate = 16000u32;
        let mut s = vec![0.02f32; 70 * 16000];
        assert_eq!(should_cut_segment(&s, rate), None);
        let pause = 30 * 16000;
        s[pause..pause + 23 * 320].fill(0.0005);
        assert_eq!(should_cut_segment(&s[..35 * 16000], rate), None);
        assert_eq!(should_cut_segment(&s[..36 * 16000], rate), Some(pause + 11 * 320));
        s[pause] = 0.2;
        assert_eq!(should_cut_segment(&s[..36 * 16000], rate), None);
    }

    #[test]
    fn resampling_matches_scalar_kernels_at_edges_and_phase_wraps() {
        use super::{build_kernel, CachedKernel};
        for rate in [44100, 48000] {
            let kernel = build_kernel(rate);
            for len in [1, 37, 82, 440, 441, 442, 2237, 96013] {
                let x: Vec<f32> = (0..len).map(|i| ((i * 37 % 107) as f32 - 50.) / 80.).collect();
                let out = resample(&x, rate);
                assert_eq!(out.len(), (len as f64 / (rate as f64 / 16000.)) as usize);
                for (i, &sample) in out.iter().enumerate() {
                    let (mut acc, mut sum) = (0.0f32, 0.0f32);
                    match &kernel {
                        CachedKernel::IntegerDecim { factor, half, taps } => {
                            let center = i * factor;
                            for n in center.saturating_sub(*half)..=(center + half).min(len - 1) {
                                let w = taps[n + half - center];
                                acc += x[n] * w;
                                sum += w;
                            }
                            if center >= *half && center + half < len { sum = 1.; }
                        }
                        CachedKernel::General { ratio, half, steps, table, .. } => {
                            let p = i as f64 * ratio;
                            for n in (p - half).ceil() as usize..=((p + half).floor() as usize).min(len - 1) {
                                let w = table[((n as f64 - p + half) * steps).round() as usize];
                                acc += x[n] * w;
                                sum += w;
                            }
                        }
                    }
                    assert_eq!(sample.to_bits(), (acc / sum).to_bits(), "{rate} n={len} i={i}");
                }
            }
        }
    }

    #[test]
    fn fast_decim_resample_preserves_sine() {
        // 48 kHz 1 kHz 正弦波重采样到 16 kHz 后，幅度和频率保持一致
        let n = 48000;
        let x: Vec<f32> = (0..n).map(|i| (2.0 * std::f32::consts::PI * 1000.0 * i as f32 / 48000.0).sin() * 0.5).collect();
        let y = resample(&x, 48000);
        assert_eq!(y.len(), 16000);
        let mid_rms = (y[2000..14000].iter().map(|v| v * v).sum::<f32>() / 12000.0).sqrt();
        let expect_rms = 0.5 / std::f32::consts::SQRT_2;
        assert!((mid_rms - expect_rms).abs() < 0.02, "mid_rms={mid_rms} expect={expect_rms}");
    }

    #[test]
    fn whisper_conditioning_boosts_soft_speech_and_gates_silence() {
        // 纯静音返回 None
        let silence = vec![0.0001f32; 16000];
        assert!(prepare_for_asr(&silence).is_none());

        // 模拟轻声说话（-38 dBFS 人声 + 极低底噪 + 40 Hz 嗡鸣）
        let mut soft = vec![0.0f32; 24000];
        for (i, s) in soft.iter_mut().enumerate() {
            let hum = 0.002 * (2.0 * std::f32::consts::PI * 30.0 * i as f32 / 16000.0).sin();
            let voice = if (4000..20000).contains(&i) {
                0.015 * (2.0 * std::f32::consts::PI * 440.0 * i as f32 / 16000.0).sin()
            } else {
                0.0
            };
            *s = hum + voice;
        }
        let prep = prepare_for_asr(&soft).expect("soft speech should be kept");
        assert!(prep.gain_db >= 12.0, "expected substantial lift for soft speech, got {} dB", prep.gain_db);
        let peak = prep.pcm.iter().fold(0.0f32, |m, x| m.max(x.abs()));
        assert!(peak <= 0.985 && peak >= 0.08, "peak={peak}");
        assert_eq!(prep.pcm.len(), soft.len() + 5120);
        for sample in &mut soft { *sample *= 0.25; }
        assert_eq!(prepare_for_asr(&soft).unwrap().gain_db, 28.0);
    }
}

#[cfg(test)]
mod meter_tests {
    use super::*;

    #[test]
    fn volume_remains_distinct_after_silence_and_long_speech() {
        let live = Mutex::new(CaptureState::new(16000));
        reset_level();
        for i in 0..18_000 {
            let db = [-120., -63., -54., -42., -32., -20., -8.][i % 7];
            let frame = [10.0f32.powf(db / 20.); 320];
            publish(&live, &frame[..159]);
            publish(&live, &frame[159..]);
            assert!((level() - level_of(db)).abs() < 0.001);
            assert_eq!(level(), 0.);
            if i % 1500 == 1499 { live.lock().unwrap().release_before((i+1)*320); }
        }
        let values = [-120., -63., -54., -42., -32., -20., -8.].map(level_of);
        assert!(values.windows(2).all(|pair| pair[1] > pair[0]));
        assert_eq!(level_of(f32::NAN), 0.);
    }

    #[test]
    #[ignore = "指定山谷生成的 16kHz 单声道诊断 WAV，只输出波形统计"]
    fn replay_meter() {
        let bytes = std::fs::read(std::env::var_os("VALLEY_METER_WAV").unwrap()).unwrap();
        assert_eq!(&bytes[0..4], b"RIFF");
        assert_eq!(&bytes[24..28], &16000u32.to_le_bytes());
        assert_eq!(&bytes[32..36], &[2, 0, 16, 0]);
        let live = Mutex::new(CaptureState::new(16000));
        reset_level();
        let mut levels = Vec::new();
        for chunk in bytes[44..].chunks_exact(1280) {
            let samples: Vec<_> = chunk.chunks_exact(2)
                .map(|v| i16::from_le_bytes([v[0],v[1]]) as f32 / 32768.).collect();
            publish(&live, &samples);
            levels.push(level());
        }
        for (i, part) in levels.chunks(250).enumerate() {
            println!("{}s: {} samples, {} saturated, {} changes", i * 10, part.len(),
                part.iter().filter(|&&x| x >= 0.999).count(),
                part.windows(2).filter(|x| (x[1] - x[0]).abs() > 0.01).count());
        }
        assert!(levels.windows(2).any(|x| (x[1] - x[0]).abs() > 0.15));
    }
}
