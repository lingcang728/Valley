//! 只有这个线程持有识别引擎。每个请求有自己的回信通道，放弃接收就不会串到下次口述。
use super::{
    audio, decode_piece,
    engine::{Engine, Style},
    Piece,
};
use crossbeam_channel as mpsc;
use std::sync::{
    atomic::{AtomicBool, AtomicU64, Ordering},
    Arc,
};
use std::time::{Duration, Instant};

pub(super) type Outcome = Result<Option<Piece>, String>;

struct Job {
    request: [u64; 2],
    style: Style,
    samples: Vec<f32>,
    rate: u32,
    reply: mpsc::Sender<Outcome>,
    cancelled: Arc<AtomicBool>,
}

pub(super) struct Pending {
    pub rx: mpsc::Receiver<Outcome>,
    pub consumed: usize,
    cancelled: Arc<AtomicBool>,
}

impl Drop for Pending {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Release);
    }
}

pub(super) struct Decoder {
    tx: mpsc::Sender<Job>,
    ready: Arc<AtomicBool>,
    prewarm: mpsc::Sender<()>,
    last_warm_ms: Arc<AtomicU64>,
}

// 沿用 Hex 在录音开始时唤醒空闲模型的思路，见 docs/licenses/hex-runtime.md。
// 新进程已在 serve 内做过一次预热，正常连续听写绝不重复推理。
fn warm_due(resident: bool, idle: Duration) -> bool {
    !resident || idle >= Duration::from_secs(120)
}

fn warm_start(engine: &mut Option<Engine>, idle: Duration, ready: &AtomicBool, ms: &AtomicU64) -> bool {
    let resident = engine.as_mut().is_some_and(|e| e.ready && e.alive());
    if !warm_due(resident, idle) {
        return false;
    }
    ready.store(false, Ordering::Release);
    let start = Instant::now();
    let result = if let Some(e) = engine.as_mut().filter(|_| resident) {
        e.rewarm()
    } else {
        *engine = None;
        Engine::spawn().and_then(|mut child| {
            child.wait_ready(Duration::from_secs(60))?;
            *engine = Some(child);
            Ok(())
        })
    };
    match result {
        Ok(()) => {
            ms.store(start.elapsed().as_millis() as u64, Ordering::Release);
            ready.store(true, Ordering::Release);
        }
        Err(e) => {
            // 不让坏进程吞掉接下来实际录音的重试机会。
            *engine = None;
            ms.store(0, Ordering::Release);
            eprintln!("识别预热失败：{e}");
        }
    }
    true
}

impl Decoder {
    pub fn start() -> Self {
        let (tx, rx) = mpsc::unbounded::<Job>();
        let ready = Arc::new(AtomicBool::new(false));
        let status = ready.clone();
        let (prewarm, hints) = mpsc::bounded(1);
        let last_warm_ms = Arc::new(AtomicU64::new(0));
        let ms = last_warm_ms.clone();
        std::thread::Builder::new()
            .name("asr".into())
            .spawn(move || {
                let mut engine = None;
                warm_start(&mut engine, Duration::ZERO, &status, &ms);
                let mut last = Instant::now();
                loop {
                    // 录音优先。多个唤醒提示合并，冷启动期间不会再排一次预热。
                    let job = mpsc::select_biased! {
                        recv(rx) -> job => match job { Ok(job) => job, Err(_) => break },
                        recv(hints) -> hint => {
                            if hint.is_err() { break; }
                            if warm_start(&mut engine, last.elapsed(), &status, &ms) {
                                last = Instant::now();
                            }
                            continue;
                        }
                    };
                    if job.cancelled.load(Ordering::Acquire) {
                        continue;
                    }
                    let result = run(job.samples, job.rate, &job.cancelled, |pcm| {
                        if engine.is_none() {
                            engine = Some(Engine::spawn()?);
                        }
                        let eng = engine.as_mut().unwrap();
                        let text = eng.transcribe(pcm, job.style, job.request);
                        status.store(eng.ready, Ordering::Release);
                        text
                    });
                    last = Instant::now();
                    let _ = job.reply.send(result);
                }
            })
            .expect("ASR worker");
        Self {
            tx,
            ready,
            prewarm,
            last_warm_ms,
        }
    }

    pub fn prewarm(&self) {
        let _ = self.prewarm.try_send(());
    }

    pub fn last_warm_ms(&self) -> u64 {
        self.last_warm_ms.load(Ordering::Acquire)
    }

    pub fn ready(&self) -> bool {
        self.ready.load(Ordering::Acquire)
    }

    pub fn submit(&self, samples: Vec<f32>, rate: u32, style: Style, request: [u64; 2]) -> Pending {
        let (reply, rx) = mpsc::bounded(1);
        let cancelled = Arc::new(AtomicBool::new(false));
        let pending = Pending {
            rx,
            consumed: samples.len(),
            cancelled: cancelled.clone(),
        };
        // 工人意外退出时 reply 随任务释放，接收方按识别失败处理。
        let _ = self.tx.send(Job {
            request,
            style,
            samples,
            rate,
            reply,
            cancelled,
        });
        pending
    }
}

fn run(
    samples: Vec<f32>,
    rate: u32,
    cancelled: &AtomicBool,
    mut transcribe: impl FnMut(&[f32]) -> Result<(String, u64), String>,
) -> Outcome {
    let pcm = if rate == 16000 {
        samples
    } else {
        audio::resample(&samples, rate)
    };
    decode_piece(&pcm, |input| {
        if cancelled.load(Ordering::Acquire) {
            return Err("已取消".into());
        }
        transcribe(input)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_idle_or_dead_workers_need_another_warmup() {
        assert!(warm_due(false, Duration::ZERO));
        assert!(!warm_due(true, Duration::from_secs(119)));
        assert!(warm_due(true, Duration::from_secs(120)));
    }

    #[test]
    fn cancel_disables_retry_and_isolates_the_next_recording() {
        let (tx, rx) = mpsc::unbounded();
        let decoder = Decoder {
            tx,
            ready: Arc::new(AtomicBool::new(true)),
            prewarm: mpsc::bounded(1).0,
            last_warm_ms: Arc::new(AtomicU64::new(0)),
        };
        let pcm = (0..16000).map(|i| (i as f32 * 0.12).sin() * 0.03).collect();
        let old = decoder.submit(pcm, 16000, Style::Clean, [1, 0]);
        let old_job = rx.recv().unwrap();
        let next = decoder.submit(vec![0.; 1600], 16000, Style::Clean, [2, 0]);
        let mut handle = Some(old);
        let result = run(old_job.samples, old_job.rate, &old_job.cancelled, |_| {
            drop(handle.take().expect("must not retry after cancellation"));
            Ok((String::new(), 5))
        });
        assert!(result.is_err());
        assert!(old_job.reply.send(result).is_err());
        let new_job = rx.recv().unwrap();
        assert!(!new_job.cancelled.load(Ordering::Acquire));
        new_job.reply.send(Ok(None)).ok().unwrap();
        assert!(matches!(next.rx.recv(), Ok(Ok(None))));
    }
}
