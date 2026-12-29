//! 只有这个线程持有识别引擎。每个请求有自己的回信通道，放弃接收就不会串到下次口述。
use super::{
    audio,
    engine::{Engine, Style},
};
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
