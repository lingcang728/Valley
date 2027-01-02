//! 录音与语音预处理：
//! - 按下时打开选定输入设备（按设备名匹配，空则用系统默认），松开时保留短暂尾音不切最后一字。
//! - 音频回调内增量记录 20ms 帧分贝，长口述切段检测 O(1) 零拷贝，不再每 250ms 克隆整段原始 PCM。
//! - 缓存带限重采样核（48kHz→16kHz 走定长整数倍抽取 FIR，速度提升数十倍）。
//! - 轻声语音增强管线（prepare_for_asr）：75 Hz 高通去低频嗡鸣 → 静音/纯风扇防幻觉闸门 → 语音感知自适应响度归一化 + 软拐点限幅 → 首尾 160ms 静音缓冲防吞首尾字。

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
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
        }
    }

    fn push_mono(&mut self, mono: &[f32]) {
        self.samples.extend_from_slice(mono);
        for &s in mono {
            let v = s as f64;
            self.acc_sq += v * v;
            self.acc_n += 1;
            if self.acc_n >= self.frame_len {
                let rms = (self.acc_sq / self.acc_n as f64).sqrt() as f32;
                let db = 20.0 * rms.max(1e-6).log10();
                self.frame_dbs.push(db);
                self.acc_sq = 0.0;
                self.acc_n = 0;
            }
        }
    }
}

pub(crate) enum Cut {
    Wait,
    /// `lead`：开头这么多样本上一段已经识别过，只给这一段当上文，拼接时去掉重复（见 `text::drop_overlap`）。
    Audio { samples: Vec<f32>, rate: u32, lead: usize },
}

impl CaptureState {
    fn release_before(&mut self, from: usize) {
        let n = from.saturating_sub(self.base);
        if n == 0 || n > self.samples.len() || n % self.frame_len != 0 { return; }
        self.samples.drain(..n);
        self.frame_dbs.drain(..n / self.frame_len);
        self.base = from;
    }

    fn cut(&self, from: usize, rate: u32) -> Cut {
        self.cut_with(from, rate, valley_text::speech::Cuts::DESKTOP)
    }

    fn cut_with(&self, from: usize, rate: u32, cuts: valley_text::speech::Cuts) -> Cut {
        let Some(from) = from.checked_sub(self.base) else { return Cut::Wait };
        let start = from / self.frame_len;
        let Some(dbs) = self.frame_dbs.get(start..) else { return Cut::Wait };
        if let Some(frames) = valley_text::speech::cut_frames(dbs, cuts) {
            let end = ((start + frames) * self.frame_len).min(self.samples.len());
            if end > from {
                // 切点附近快语速、轻声时容易吞字。缓冲里还留着上一段最后一小截（见 TakeSegment），
                // 一起送去识别，让切点两边的字都有完整的上下文。
                let lead = from.min(OVERLAP_FRAMES * self.frame_len);
                return Cut::Audio { samples: self.samples[from - lead..end].to_vec(), rate, lead };
            }
        }
        Cut::Wait
    }
}

/// 黄金回放用：照录音线程 `TakeSegment` / `Stop` 的顺序喂入 16 kHz 样本，按生产规则切段。
#[cfg(test)]
pub(crate) struct ReplayCapture {
    state: CaptureState,
    cuts: valley_text::speech::Cuts,
}

#[cfg(test)]
impl ReplayCapture {
    pub(crate) fn with_cuts(cuts: valley_text::speech::Cuts) -> Self {
        Self { state: CaptureState::new(16000), cuts }
    }

    pub(crate) fn push(&mut self, pcm: &[f32]) {
        self.state.push_mono(pcm);
    }

    pub(crate) fn take_segment(&mut self, from: usize) -> Cut {
        let keep_from = from.saturating_sub(OVERLAP_FRAMES * self.state.frame_len);
        if keep_from > self.state.base {
            self.state.release_before(keep_from);
        }
        self.state.cut_with(from, 16000, self.cuts)
    }

    /// 返回还没释放的样本和它们的起始序号，同 `Recorder::stop_buffer`。
    pub(crate) fn stop(self) -> (Vec<f32>, usize) {
        (self.state.samples, self.state.base)
    }
}

enum Cmd {
    Start {
        mic: String,
        reply: Sender<Result<String, String>>,
    },
    /// 零拷贝检查从 `from` 起是否满足长口述停顿切段；只有真正需要切段时才返回那一段样本。
    TakeSegment {
        from: usize,
        archive: bool,
        reply: Sender<Cut>,
    },
    Stop(Sender<(Vec<f32>, u32, usize, Vec<f32>)>),
}

/// 正在用说话键听写。同时在录纪要的话，这段话是说给输入框的，不进纪要。
pub(crate) static DICTATING: AtomicBool = AtomicBool::new(false);

pub struct Recorder {
    tx: Sender<Cmd>,
}

impl Recorder {
    pub fn new() -> Self {
        let (tx, rx) = mpsc::channel::<Cmd>();
        std::thread::Builder::new()
            .name("recorder".into())
            .spawn(move || {
                let mut live: Option<(cpal::Stream, Arc<Mutex<CaptureState>>, u32)> = None;
                let mut prefix = Vec::new();
                for cmd in rx {
                    match cmd {
                        Cmd::Start { mic, reply } => {
                            live = None;
                            prefix.clear();
                            reset_level();
                            match open(&mic) {
                                Ok((stream, state, rate, name)) => {
                                    live = Some((stream, state, rate));
                                    let _ = reply.send(Ok(name));
                                }
                                Err(e) => {
                                    let _ = reply.send(Err(e));
                                }
                            }
                        }
                        Cmd::TakeSegment { from, archive, reply } => {
                            let result = live.as_ref().map_or(Cut::Wait, |(_, state, rate)| {
                                let mut state = state.lock().unwrap();
                                // 只归档已提交且即将释放的部分。重试和 Stop 留在原采样缓冲里。
                                let mut released = None;
                                // 切点前 OVERLAP_FRAMES 帧先不释放，留给下一段当上文。
                                let keep_from = from.saturating_sub(OVERLAP_FRAMES * state.frame_len);
                                if !cfg!(debug_assertions) && keep_from > state.base {
                                    let count = keep_from - state.base;
                                    if archive && count <= state.samples.len() && count % state.frame_len == 0 {
                                        released = Some(state.samples[..count].to_vec());
                                    }
                                    state.release_before(keep_from);
                                }
                                let cut = state.cut(from, *rate);
                                drop(state);
                                if let Some(raw) = released { prefix.extend(resample(&raw, *rate)); }
                                cut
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
                                drop(guard);
                                let _ = reply.send((samples, rate, base, std::mem::take(&mut prefix)));
                                drop(stream);
                            } else {
                                let _ = reply.send((Vec::new(), 16000, 0, Vec::new()));
                            }
                            LEVEL.store(0f32.to_bits(), Ordering::Relaxed);
                        }
                    }
                }
            })
            .expect("recorder thread");
        Self { tx }
    }

    /// 按当前设置打开麦克风，返回实际打开的设备名。
    pub fn start(&self, cfg: &crate::config::Config) -> Result<String, String> {
        DICTATING.store(true, Ordering::Relaxed);
        let (tx, rx) = mpsc::channel();
        self.tx
            .send(Cmd::Start {
                mic: cfg.mic.clone(),
                reply: tx,
            })
            .map_err(|e| e.to_string())?;
        rx.recv().map_err(|e| e.to_string())?
    }

    pub(crate) fn take_segment_if_ready(&self, from: usize, archive: bool) -> Cut {
        let (tx, rx) = mpsc::channel();
        if self.tx.send(Cmd::TakeSegment { from, archive, reply: tx }).is_err() {
            return Cut::Wait;
        }
        rx.recv().unwrap_or(Cut::Wait)
    }

    /// 停止录音，返回原采样率单声道样本及采样率。
    pub fn stop_raw(&self) -> (Vec<f32>, u32) {
        let (samples, rate, _, _) = self.stop_buffer();
        (samples, rate)
    }

    pub(crate) fn stop_buffer(&self) -> (Vec<f32>, u32, usize, Vec<f32>) {
        DICTATING.store(false, Ordering::Relaxed);
        let (tx, rx) = mpsc::channel();
        if self.tx.send(Cmd::Stop(tx)).is_err() {
            return (Vec::new(), 16000, 0, Vec::new());
        }
        rx.recv().unwrap_or((Vec::new(), 16000, 0, Vec::new()))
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

pub(crate) fn pick_device(host: &cpal::Host, mic: &str) -> Result<(cpal::Device, String), String> {
    let mut devices: Vec<(cpal::Device, String, String)> = Vec::new();
    // 系统默认时直接取默认设备，不逐个访问其他驱动。
    if !mic.trim().is_empty() {
        if let Ok(iter) = host.input_devices() {
            for d in iter {
                let (name, full) = device_label(&d);
                devices.push((d, name, full));
            }
        }
    }

    // 1. 按设置里选的设备名匹配。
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

    // 2. 回退系统默认输入设备。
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

fn open(mic: &str) -> Result<(cpal::Stream, Arc<Mutex<CaptureState>>, u32, String), String> {
    let host = cpal::default_host();
    let (device, chosen_name) = pick_device(&host, mic)?;
    let config = device.default_input_config().map_err(|e| format!("读不到麦克风格式：{e}"))?;
    let rate = config.sample_rate() as u32;
    let channels = config.channels() as usize;
    let state = Arc::new(Mutex::new(CaptureState::new(rate)));
    let sink = state.clone();
    let err = |e| eprintln!("录音出错：{e}");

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

pub use valley_text::speech::{overlap_samples, should_cut_frames, should_cut_segment, OVERLAP_FRAMES, SEGMENT_SECONDS};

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

pub use valley_text::speech::{possible_speech, prepare_for_asr, PreparedAudio};

#[cfg(test)]
mod tests {
    use super::{match_score, prepare_for_asr, resample, should_cut_segment};

    #[test]
    fn long_capture_retains_uncommitted_samples_and_partial_frames() {
        use super::{CaptureState, Cut};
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
            if let Cut::Audio { samples, .. } = state.cut(from, 48000) {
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
    #[ignore = "仅在显式提供山谷诊断 WAV 和正式版路径时运行，向终端打印转写"]
    fn replay_dictation() {
        use crate::{dict, engine, text};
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
            if let super::Cut::Audio { samples, .. } = state.cut(state.base, 16000) {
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
                engine.transcribe(pcm, engine::Style::Clean, [1, start as u64])
            }).unwrap() {
                println!("{:.2}..{:.2}s +{:.1}dB {}ms {}", start as f32 / 16000.,
                         cursor as f32 / 16000., piece.gain_db, piece.ms, piece.text);
                transcripts.push(dict::with(|d| valley_text::pipeline::segment(d, "", &piece.text, false)).aliased);
            }
        }
        assert_eq!(cursor * 2, bytes.len() - 44);
        assert!(!transcripts.is_empty());
        drop(engine);
        println!("{}", text::join_parts(&transcripts));
    }

    #[test]
    fn device_name_matching() {
        assert_eq!(match_score("麦克风阵列 (Senary Audio)", "麦克风阵列 (Senary Audio)", "麦克风阵列 (Senary Audio)"), 100);
        assert!(match_score("麦克风阵列 (Senary Audio)", "麦克风阵列", "麦克风阵列 (Senary Audio)") >= 90);
        assert!(match_score("VioRelay Audio (Relay)", "VioRelay Audio", "VioRelay Audio (Relay)") >= 90);
        assert_eq!(match_score("别的麦克风", "麦克风阵列 (Senary Audio)", "麦克风阵列 (Senary Audio)"), 0);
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
        // 连续快语速在 40s 后允许用 240ms 自然换气停顿切段，不再拖成 75~80s 巨段
        let mut fast = vec![0.02f32; 45 * 16000];
        // 制造 14 帧（280ms）短换气停顿 + 几帧轻声起伏使 voice-floor>=6dB
        let breath = 38 * 16000;
        fast[breath..breath + 14 * 320].fill(0.0005);
        for k in (10..36).step_by(2) {
            fast[k * 16000..k * 16000 + 8 * 320].fill(0.0005);
        }
        assert_eq!(should_cut_segment(&fast[..39 * 16000], rate), None);
        let cut = should_cut_segment(&fast[..41 * 16000], rate);
        assert!(cut.is_some(), "expected soft breath cut past 40s");
        let cut_pos = cut.unwrap();
        assert!(cut_pos >= breath && cut_pos <= breath + 14 * 320, "cut_pos={cut_pos} breath={breath}");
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
