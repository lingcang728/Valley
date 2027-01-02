//! 只有这个线程持有识别引擎。每个请求有自己的回信通道，放弃接收就不会串到下次口述。
use super::{
    audio,
    engine::{Engine, Style},
};
use valley_text::cloud_asr::CloudAsr;
use valley_text::speech::{decode_piece_mode, Decoded};
use crossbeam_channel as mpsc;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
use std::time::Duration;

pub(super) type Outcome = Result<Decoded, String>;

struct Job {
    request: [u64; 2],
    style: Style,
    samples: Vec<f32>,
    rate: u32,
    live: bool,
    reply: mpsc::Sender<Outcome>,
    cancelled: Arc<AtomicBool>,
}

pub(super) struct Pending {
    pub rx: mpsc::Receiver<Outcome>,
    pub consumed: usize,
    cancelled: Arc<AtomicBool>,
    by_cloud: Arc<AtomicBool>,
}

impl Pending {
    /// 收到的结果是不是云端识别的。
    pub fn by_cloud(&self) -> bool {
        self.by_cloud.load(Ordering::Acquire)
    }
}

impl Drop for Pending {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Release);
    }
}

#[derive(Clone)]
pub(super) struct Decoder {
    tx: mpsc::Sender<Job>,
    ready: Arc<AtomicBool>,
}

impl Decoder {
    pub fn start() -> Self {
        let (tx, rx) = mpsc::unbounded::<Job>();
        let ready = Arc::new(AtomicBool::new(false));
        let status = ready.clone();
        std::thread::Builder::new()
            .name("asr".into())
            .spawn(move || {
                let mut engine = Engine::spawn()
                    .and_then(|mut eng| {
                        eng.wait_ready(Duration::from_secs(90))?;
                        Ok(eng)
                    })
                    .map_err(|e| eprintln!("识别预热失败：{e}"))
                    .ok();
                status.store(engine.is_some(), Ordering::Release);
                for job in rx {
                    if job.cancelled.load(Ordering::Acquire) {
                        continue;
                    }
                    let result = run(job.samples, job.rate, job.live, &job.cancelled, |pcm| {
                        if engine.is_none() {
                            engine = Some(Engine::spawn()?);
                        }
                        let eng = engine.as_mut().unwrap();
                        let text = eng.transcribe(pcm, job.style, job.request);
                        status.store(eng.ready, Ordering::Release);
                        text
                    });
                    let _ = job.reply.send(result);
                }
            })
            .expect("ASR worker");
        Self { tx, ready }
    }

    pub fn ready(&self) -> bool {
        self.ready.load(Ordering::Acquire)
    }

    pub fn submit(&self, samples: Vec<f32>, rate: u32, style: Style, request: [u64; 2], live: bool) -> Pending {
        let (reply, rx) = mpsc::bounded(1);
        let cancelled = Arc::new(AtomicBool::new(false));
        let pending = Pending {
            rx,
            consumed: samples.len(),
            cancelled: cancelled.clone(),
            by_cloud: Arc::default(),
        };
        // 工人意外退出时 reply 随任务释放，接收方按识别失败处理。
        let _ = self.tx.send(Job {
            request,
            style,
            samples,
            rate,
            live,
            reply,
            cancelled,
        });
        pending
    }

    /// 手动选了云端时用：这一段发给云端，连不上就转给本地识别，回信通道不变。
    pub fn submit_cloud(&self, cloud: CloudAsr, samples: Vec<f32>, rate: u32, style: Style, request: [u64; 2], live: bool) -> Pending {
        let (reply, rx) = mpsc::bounded(1);
        let cancelled = Arc::new(AtomicBool::new(false));
        let by_cloud = Arc::new(AtomicBool::new(false));
        let pending = Pending { rx, consumed: samples.len(), cancelled: cancelled.clone(), by_cloud: by_cloud.clone() };
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let pcm = if rate == 16000 { samples } else { audio::resample(&samples, rate) };
            let cloud = CloudAsr { vocab: super::dict::hot_words(), ..cloud };
            match cloud.piece(&pcm, live) {
                Ok(piece) => {
                    by_cloud.store(true, Ordering::Release);
                    let _ = reply.send(Ok(piece));
                }
                Err(e) => {
                    eprintln!("云端识别失败，改用本地：{e}");
                    let _ = tx.send(Job { request, style, samples: pcm, rate: 16000, live, reply, cancelled });
                }
            }
        });
        pending
    }
}

fn run(
    samples: Vec<f32>,
    rate: u32,
    live: bool,
    cancelled: &AtomicBool,
    mut transcribe: impl FnMut(&[f32]) -> Result<(String, u64), String>,
) -> Outcome {
    let pcm = if rate == 16000 {
        samples
    } else {
        audio::resample(&samples, rate)
    };
    decode_piece_mode(&pcm, live, |input| {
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
    fn cancel_disables_retry_and_isolates_the_next_recording() {
        let (tx, rx) = mpsc::unbounded();
        let decoder = Decoder {
            tx,
            ready: Arc::new(AtomicBool::new(true)),
        };
        let pcm = (0..16000).map(|i| (i as f32 * 0.12).sin() * 0.03).collect();
        let old = decoder.submit(pcm, 16000, Style::Clean, [1, 0], false);
        let old_job = rx.recv().unwrap();
        let next = decoder.submit(vec![0.; 1600], 16000, Style::Clean, [2, 0], false);
        let mut handle = Some(old);
        let result = run(old_job.samples, old_job.rate, old_job.live, &old_job.cancelled, |_| {
            drop(handle.take().expect("must not retry after cancellation"));
            Ok((String::new(), 5))
        });
        assert!(result.is_err());
        assert!(old_job.reply.send(result).is_err());
        let new_job = rx.recv().unwrap();
        assert!(!new_job.cancelled.load(Ordering::Acquire));
        new_job.reply.send(Ok(Decoded::Empty)).ok().unwrap();
        assert!(matches!(next.rx.recv(), Ok(Ok(Decoded::Empty))));
    }
}
