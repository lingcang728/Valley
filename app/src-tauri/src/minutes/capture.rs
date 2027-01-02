//! 录纪要的声音：麦克风和电脑正在放的声音（会议软件里对方说的话）混成一条。
//! 时间按墙上的钟走，两边各自排队取；哪边没声音就补静音，录音时长和真实时间对得上。
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use serde::{Deserialize, Serialize};
use windows::Win32::System::Power::{SetThreadExecutionState, ES_CONTINUOUS, ES_SYSTEM_REQUIRED};

use super::cut::RATE;
use super::media::Resampler;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Source {
    Mic,
    System,
    #[default]
    Both,
}

/// 一路声音的排队。攒够一点再开始放，免得驱动一顿一顿地送时断断续续。
#[derive(Default)]
struct Queue {
    buf: VecDeque<f32>,
    going: bool,
}
const CUSHION: usize = RATE * 12 / 100;
impl Queue {
    fn take(&mut self, n: usize, out: &mut [f32]) {
        if !self.going && self.buf.len() >= CUSHION {
            self.going = true;
        }
        if !self.going {
            return;
        }
        // 设备的钟和墙上的钟有一点差，攒多了丢掉多的。
        if self.buf.len() > n + RATE {
            self.buf.drain(..self.buf.len() - n - CUSHION);
        }
        let have = n.min(self.buf.len());
        for (o, v) in out.iter_mut().zip(self.buf.drain(..have)) {
            *o += v;
        }
        self.going = have == n;
    }
}

struct Line {
    _stream: cpal::Stream,
    rx: mpsc::Receiver<Vec<f32>>,
    rs: Resampler,
    dead: Arc<AtomicBool>,
    queue: Queue,
}

fn open(system: bool, mic: &str) -> Result<Line, String> {
    let host = cpal::default_host();
    // 在播放设备上开录音流，系统就会把正在播放的声音给过来。
    let (device, config) = if system {
        let d = host.default_output_device().ok_or("没有可用的扬声器")?;
        let c = d.default_output_config().map_err(|e| format!("读不到扬声器格式：{e}"))?;
        (d, c)
    } else {
        let (d, _) = crate::audio::pick_device(&host, mic)?;
        let c = d.default_input_config().map_err(|e| format!("读不到麦克风格式：{e}"))?;
        (d, c)
    };
    let rate = config.sample_rate() as u32;
    let ch = config.channels().max(1) as usize;
    let (tx, rx) = mpsc::channel();
    let dead = Arc::new(AtomicBool::new(false));
    let gone = dead.clone();
    let err = move |_| gone.store(true, Ordering::Relaxed);
    let cfg: cpal::StreamConfig = config.clone().into();
    macro_rules! stream {
        ($t:ty, $f:expr) => {
            device.build_input_stream(
                cfg,
                move |d: &[$t], _: &_| {
                    let _ = tx.send(d.chunks_exact(ch).map(|f| f.iter().map($f).sum::<f32>() / ch as f32).collect::<Vec<f32>>());
                },
                err,
                None,
            )
        };
    }
    let stream = match config.sample_format() {
        cpal::SampleFormat::F32 => stream!(f32, |&s| s),
        cpal::SampleFormat::I16 => stream!(i16, |&s| s as f32 / 32768.0),
        cpal::SampleFormat::I32 => stream!(i32, |&s| s as f32 / 2147483648.0),
        f => return Err(format!("不支持的采样格式：{f:?}")),
    }
    .map_err(|e| format!("打不开{}：{e}", if system { "电脑声音" } else { "麦克风" }))?;
    stream.play().map_err(|e| format!("录音启动失败：{e}"))?;
    Ok(Line { _stream: stream, rx, rs: Resampler::new(rate), dead, queue: Queue::default() })
}

/// 录音进行中给界面看的：音量和有没有暂停。
#[derive(Default)]
pub struct Control {
    pub stop: AtomicBool,
    pub paused: AtomicBool,
    level: AtomicU32,
}
impl Control {
    pub fn level(&self) -> f32 {
        f32::from_bits(self.level.load(Ordering::Relaxed))
    }
}

/// 一直录到叫停，每约 100 毫秒交一块 16 kHz 单声道。打不开设备时马上返回错误。
pub fn run(source: Source, mic: &str, ctl: &Control, opened: impl FnOnce(), mut each: impl FnMut(&[f32]) -> Result<(), String>) -> Result<(), String> {
    let wanted: Vec<bool> = match source {
        Source::Mic => vec![false],
        Source::System => vec![true],
        Source::Both => vec![false, true],
    };
    let mut lines: Vec<Option<Line>> = Vec::new();
    for &system in &wanted {
        lines.push(Some(open(system, mic)?));
    }
    opened();
    // 录着的时候电脑不自动睡眠。
    unsafe { SetThreadExecutionState(ES_CONTINUOUS | ES_SYSTEM_REQUIRED) };
    let mut from = Instant::now();
    let mut done = 0usize;
    let mut retry = Instant::now();
    let result = loop {
        if ctl.stop.load(Ordering::Relaxed) {
            break Ok(());
        }
        std::thread::sleep(Duration::from_millis(100));
        for (line, &system) in lines.iter_mut().zip(&wanted) {
            if line.as_ref().is_some_and(|l| l.dead.load(Ordering::Relaxed)) {
                *line = None;
            }
            if let Some(l) = line {
                while let Ok(pcm) = l.rx.try_recv() {
                    l.queue.buf.extend(l.rs.push(&pcm));
                }
            } else if retry.elapsed() > Duration::from_secs(3) {
                // 拔了耳机、换了设备：隔几秒再接一次，期间补静音。
                retry = Instant::now();
                *line = open(system, mic).ok();
            }
        }
        let want = (from.elapsed().as_secs_f64() * RATE as f64) as usize;
        let n = want - done;
        if ctl.paused.load(Ordering::Relaxed) || n > 5 * RATE {
            // 暂停，或者电脑睡了一觉：这段时间不算进录音。
            from = Instant::now();
            done = 0;
            lines.iter_mut().flatten().for_each(|l| l.queue = Queue::default());
            ctl.level.store(0, Ordering::Relaxed);
            continue;
        }
        done = want;
        let mut out = vec![0f32; n];
        for (line, &system) in lines.iter_mut().zip(&wanted) {
            let Some(l) = line else { continue };
            if !system && crate::audio::DICTATING.load(Ordering::Relaxed) {
                l.queue.take(n, &mut vec![0f32; n]);
            } else {
                l.queue.take(n, &mut out);
            }
        }
        let peak = out.iter().fold(0f32, |m, v| m.max(v.abs()));
        ctl.level.store(peak.min(1.0).to_bits(), Ordering::Relaxed);
        if let Err(e) = each(&out) {
            break Err(e);
        }
    };
    unsafe { SetThreadExecutionState(ES_CONTINUOUS) };
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn queue_pads_silence_and_keeps_order() {
        let mut q = Queue::default();
        let mut out = vec![0f32; 1600];
        q.buf.extend(vec![0.5; 100]);
        q.take(1600, &mut out);
        assert!(out.iter().all(|&v| v == 0.0), "没攒够先不放");
        q.buf.extend(vec![0.5; 3000]);
        q.take(1600, &mut out);
        assert!(out.iter().all(|&v| v == 0.5));
        q.buf.extend(vec![0.1; RATE * 3]);
        q.take(1600, &mut out);
        assert!(q.buf.len() <= CUSHION);
    }
}
