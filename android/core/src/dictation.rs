//! 一次口述：麦克风样本进来，满 14 秒遇到停顿就切一段交给识别线程，松手后只剩最后一小段要等。
//! 不依赖 JNI，识别器也是传进来的，可以在电脑上测。

use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use valley_text::cloud_asr::{self, CloudAsr};
use valley_text::dict::Dict;
use valley_text::handoff::{Action as HandoffAction, Event as HandoffEvent, Handoff};
use valley_text::pipeline;
use valley_text::polish::{ApiUsage, ChunkTrace, DeepApi, PolishStyle, TOO_SLOW};
use valley_text::rolling::{Ask, Rolling};
use valley_text::screen::{self, ScreenText};
use valley_text::speech::{cut_segment, decode_piece, overlap_samples, Cuts, Piece};

const RATE: u32 = 16_000;
/// 每多录半秒才看一次能不能切。
const CHECK_EVERY: usize = 8_000;
/// 界面阶段：0 空闲，1 识别中，2 云端整理中，3 本地太慢、已转云端识别。
static WORK_STAGE: AtomicU8 = AtomicU8::new(0);

pub fn work_stage() -> u8 {
    WORK_STAGE.load(Ordering::Acquire)
}

pub fn set_work_stage(stage: u8) {
    WORK_STAGE.store(stage, Ordering::Release);
}

pub struct DecodedPiece {
    pub piece: Option<Piece>,
    pub load_ms: u64,
    pub queue_ms: u64,
    pub backend: String,
}

/// 局域网电脑或云端识别返回的单段结果。
pub struct RemotePiece {
    pub backend: &'static str,
    pub text: String,
    pub ms: u64,
    pub gain_db: f32,
    pub empty: bool,
}

type Decoded = Result<DecodedPiece, String>;

pub enum Job {
    Load(String, Sender<Result<u64, String>>),
    Unload,
    Prefetch(Arc<AtomicBool>),
    Decode {
        pcm: Vec<f32>,
        live: bool,
        model_path: String,
        enqueued_at: Instant,
        cancelled: Arc<AtomicBool>,
        reply: Sender<Decoded>,
    },
}

/// 一次识别没跑完。`Cut` 带着停下之前已认出的文字：模型陷入重复或写满长度，后面的声音没有解码。
pub enum Failure {
    Cut(String),
    Error(String),
}

impl From<String> for Failure {
    fn from(e: String) -> Self {
        Failure::Error(e)
    }
}

/// 识别线程的主循环。`open` 装模型，返回的闭包识别一段；模型不在时 Decode 按记住的路径自己装。
pub fn worker<R>(
    jobs: Receiver<Job>,
    open: impl Fn(&str) -> Result<R, String>,
    prefetch: impl Fn(&mut R, &AtomicBool),
    mut remote: impl FnMut(&[f32], bool) -> Result<Option<RemotePiece>, String>,
    local_kind: impl Fn(&R) -> &'static str,
    mut run: impl FnMut(&mut R, &[f32]) -> Result<String, Failure>,
) {
    let mut path = String::new();
    let mut engine: Option<R> = None;
    // 最近一次 Job::Load 的起止时间；排在它后面的 Decode 把等装载的毫秒数算进 load_ms。
    let mut last_load: Option<(Instant, Instant)> = None;
    for job in jobs {
        match job {
            Job::Load(p, reply) => {
                let t = Instant::now();
                if engine.is_none() || p != path {
                    engine = None;
                    path = p;
                    match open(&path) {
                        Ok(e) => engine = Some(e),
                        Err(e) => {
                            last_load = Some((t, Instant::now()));
                            let _ = reply.send(Err(e));
                            continue;
                        }
                    }
                }
                last_load = Some((t, Instant::now()));
                let _ = reply.send(Ok(t.elapsed().as_millis() as u64));
            }
            Job::Unload => engine = None,
            Job::Prefetch(stop) => {
                if let Some(engine) = engine.as_mut() {
                    if !stop.load(Ordering::Acquire) {
                        prefetch(engine, &stop);
                    }
                }
            }
            Job::Decode { pcm, live, model_path, enqueued_at, cancelled, reply } => {
                if cancelled.load(Ordering::Acquire) {
                    continue;
                }
                let wait_ms = enqueued_at.elapsed().as_millis() as u64;
                let load_wait_ms = last_load
                    .filter(|&(_, end)| enqueued_at < end)
                    .map(|(start, end)| end.saturating_duration_since(enqueued_at.max(start)).as_millis() as u64)
                    .unwrap_or(0);
                let queue_ms = wait_ms.saturating_sub(load_wait_ms);
                let out = (|| {
                    // 先走局域网电脑显卡：在线时手机不必把本地模型装进内存；失败则原地回退本地同一段 pcm。
                    if !cancelled.load(Ordering::Acquire) {
                        if let Ok(Some(remote_piece)) = remote(&pcm, live) {
                            let piece = if remote_piece.empty {
                                None
                            } else {
                                Some(Piece {
                                    text: remote_piece.text,
                                    ms: remote_piece.ms,
                                    gain_db: remote_piece.gain_db,
                                })
                            };
                            return Ok(DecodedPiece { piece, load_ms: 0, queue_ms, backend: remote_piece.backend.into() });
                        }
                    }
                    let mut load_ms = load_wait_ms;
                    if engine.is_none() {
                        let t_load = Instant::now();
                        let use_path = if model_path.is_empty() { path.clone() } else { model_path.clone() };
                        engine = Some(open(&use_path)?);
                        path = use_path;
                        load_ms = t_load.elapsed().as_millis() as u64;
                    }
                    let engine = engine.as_mut().unwrap();
                    let backend = local_kind(engine).to_string();
                    // 半截文字不当成功交出去，那会悄悄丢话：先让 decode_piece 用原声重试，两遍都没跑完才用它。
                    let mut cut = String::new();
                    let started = Instant::now();
                    let piece = match decode_piece(&pcm, |input| {
                        if cancelled.load(Ordering::Acquire) {
                            return Err("已取消".into());
                        }
                        let t = Instant::now();
                        match run(engine, input) {
                            Ok(text) => Ok((text, t.elapsed().as_millis() as u64)),
                            Err(Failure::Error(e)) => Err(e),
                            Err(Failure::Cut(text)) => {
                                if text.chars().count() > cut.chars().count() {
                                    cut = text;
                                }
                                Err("识别没跑完".into())
                            }
                        }
                    }) {
                        Err(_) if !cut.is_empty() && !cancelled.load(Ordering::Acquire) => {
                            Some(Piece { text: cut, ms: started.elapsed().as_millis() as u64, gain_db: 0.0 })
                        }
                        other => other?,
                    };
                    Ok(DecodedPiece { piece, load_ms, queue_ms, backend })
                })();
                let _ = reply.send(out);
            }
        }
    }
}

#[derive(Deserialize, Default, Clone)]
#[serde(default)]
pub struct Finish {
    /// 忠实听写只走本机，不联网。
    pub deep: bool,
    pub base: String,
    pub key: String,
    pub model: String,
    pub style: PolishStyle,
    /// 把这次的原始声音写成 WAV 的位置；空着就不留录音。
    pub audio: String,
    /// 从手指点「说完了」到调用收尾已经过去的毫秒数，云端兜底的时限从点下去那一刻算。
    pub waited_ms: u64,
    /// 云端识别设置。
    pub cloud: CloudAsr,
}

/// 这次用了云端识别的话，为什么用、花了多久。
#[derive(Serialize, Default, Debug, Clone)]
pub struct CloudNote {
    /// manual 手动选了云端 / slow 本地太慢 / failed 本地识别失败
    pub why: &'static str,
    pub ms: u64,
    /// 松手后多久启动的云端。
    pub after_ms: u64,
}

#[derive(Serialize, Default, Debug, Clone)]
pub struct Outcome {
    pub text: String,
    pub raw: String,
    pub faithful: String,
    /// 每段识别原文。
    pub pieces: Vec<String>,
    pub segments: usize,
    /// 屏幕原文永不写盘，这里只记合并后的字数、读屏耗时与次数。
    pub screen_chars: usize,
    pub screen_ms: u32,
    pub screen_reads: u32,
    pub gain_db: f32,
    pub style: String,
    pub polished: bool,
    /// 要告诉用户的话：整理没成、有一段没听清。空着就是一切正常。
    pub note: String,
    pub guard_reasons: Vec<String>,
    pub usage: Option<ApiUsage>,
    pub audio_ms: u64,
    pub asr_ms: u64,
    pub asr_wait_ms: u64,
    pub polish_chunks: Vec<valley_text::polish::ChunkTrace>,
    pub polish_ms: u64,
    /// 若识别触发了冷装载，记录本次等待装载的毫秒数。
    pub load_ms: u64,
    /// 识别任务排队等待的累计毫秒数。
    pub asr_queue_ms: u64,
    /// 每一段推理耗时（毫秒）。
    pub piece_ms: Vec<u64>,
    /// 识别后端：lan_pc / local_sme2 / local_fast / cloud_qwen。
    pub asr_backend: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cloud: Option<CloudNote>,
}

impl Finish {
    fn ask(&self, dict: &Dict, faithful: pipeline::Faithful, screen: String) -> Ask {
        Ask {
            api: DeepApi { base: self.base.clone(), key: self.key.clone(), model: self.model.clone() },
            terms: pipeline::terms(dict, &faithful.text),
            faithful: faithful.text,
            hits: faithful.hits,
            screen,
            style: self.style,
        }
    }
}

struct Part {
    start: usize,
    end: usize,
    rx: Receiver<Decoded>,
    overlapped: bool,
    got: Option<Decoded>,
}

/// 本地收尾失败：可能是整段都没认出来，也可能是长口述补认后仍有缺段（此时 `partial` 保留已认出的文字）。
struct LocalFail {
    err: String,
    partial: Option<Outcome>,
}

impl LocalFail {
    fn into_result(self) -> Result<Outcome, String> {
        match self.partial {
            Some(out) => Ok(out),
            None => Err(self.err),
        }
    }
}

pub struct Dictation {
    jobs: Sender<Job>,
    model_path: String,
    pcm: Vec<f32>,
    from: usize,
    checked: usize,
    parts: Vec<Part>,
    /// 边说边整理：说话时就知道要怎么整理才有。
    ahead: Option<(Finish, Arc<Dict>)>,
    rolling: Rolling,
    /// 有新识别出来的段还没拿去提前整理。
    fresh: bool,
    cancelled: Arc<AtomicBool>,
    stop_prefetch: Arc<AtomicBool>,
    screen: ScreenText,
    screen_reads: u32,
    screen_ms: u32,
    released_at: Option<Instant>,
}

impl Dictation {
    pub fn new(jobs: Sender<Job>) -> Self {
        Self::new_at(jobs, String::new())
    }

    pub fn new_at(jobs: Sender<Job>, model_path: String) -> Self {
        let stop_prefetch = Arc::new(AtomicBool::new(false));
        let _ = jobs.send(Job::Prefetch(stop_prefetch.clone()));
        Self {
            stop_prefetch,
            jobs,
            model_path,
            pcm: Vec::with_capacity(RATE as usize * 60),
            from: 0,
            checked: 0,
            parts: Vec::new(),
            ahead: None,
            rolling: Rolling::default(),
            fresh: false,
            cancelled: Arc::default(),
            screen: ScreenText::default(),
            screen_reads: 0,
            screen_ms: 0,
            released_at: None,
        }
    }

    pub fn push_screen(&mut self, snap: ScreenText, ms: u32) {
        screen::merge(&mut self.screen, snap);
        self.screen_reads += 1;
        self.screen_ms = ms;
    }

    /// 开口时就告诉它说完要怎么整理，前文才能提前整理。
    pub fn polish_ahead(&mut self, how: Finish, dict: Arc<Dict>) {
        self.ahead = how.deep.then_some((how, dict));
    }

    fn screen_text(&self, faithful: &str) -> String {
        if self.screen_reads > 0 { screen::deep_text(&self.screen, faithful) } else { String::new() }
    }

    fn roll(&mut self) {
        let Some((how, dict)) = &self.ahead else { return };
        for p in self.parts.iter_mut().filter(|p| p.got.is_none()) {
            let Ok(got) = p.rx.try_recv() else { break };
            p.got = Some(got);
            self.fresh = true;
        }
        if !self.fresh || !self.rolling.idle() {
            return;
        }
        self.fresh = false;
        let mut segments = Vec::new();
        for p in &self.parts {
            match &p.got {
                Some(Ok(d)) => segments.extend(d.piece.as_ref().map(|x| (x.text.clone(), p.overlapped))),
                _ => break,
            }
        }
        if segments.is_empty() {
            return;
        }
        let faithful = pipeline::faithful(dict, &segments);
        let screen = self.screen_text(&faithful.text);
        let ask = how.ask(dict, faithful, screen);
        self.rolling.advance(ask);
    }

    pub fn push(&mut self, samples: &[i16]) {
        self.roll();
        self.pcm.extend(samples.iter().map(|&s| s as f32 / 32768.0));
        if self.pcm.len() < self.checked + CHECK_EVERY {
            return;
        }
        self.checked = self.pcm.len();
        if self.pcm.len() - self.from <= Cuts::PHONE.segment * (RATE as usize / 50) {
            return;
        }
        if let Some(n) = cut_segment(&self.pcm[self.from..], RATE, Cuts::PHONE) {
            self.submit(self.from + n, true);
        }
    }

    /// 送去识别 `from..end`，往前多带 1.2 秒，切口处的字才有上下文。
    fn submit(&mut self, end: usize, live: bool) {
        self.stop_prefetch.store(true, Ordering::Release);
        let lead = overlap_samples(RATE).min(self.from);
        let start = self.from - lead;
        let (reply, rx) = mpsc::channel();
        let pcm = self.pcm[start..end].to_vec();
        let _ = self.jobs.send(Job::Decode {
            pcm,
            live,
            model_path: self.model_path.clone(),
            enqueued_at: Instant::now(),
            cancelled: self.cancelled.clone(),
            reply,
        });
        self.parts.push(Part { start, end, rx, overlapped: lead > 0, got: None });
        self.from = end;
    }

    /// 停麦后立刻提交尾段识别，让后台读屏收尾与最后一段识别并行，消除串行等待。
    pub fn retry_copy(&self)->Option<Self>{
        if self.pcm.is_empty() || self.pcm.len()>120*RATE as usize {return None}
        Some(Self{
            jobs:self.jobs.clone(),model_path:self.model_path.clone(),pcm:self.pcm.clone(),
            screen:self.screen.clone(),screen_reads:self.screen_reads,screen_ms:self.screen_ms,
            from:0,checked:0,parts:vec![],ahead:None,rolling:Rolling::default(),fresh:false,cancelled:Arc::default(),
            released_at:None,stop_prefetch:Arc::default(),
        })
    }

    /// 识别前的原始声音，没经过增益和高通，事后才能查清是录音不好还是识别不好。
    pub fn save_wav(&self, path: &std::path::Path) -> std::io::Result<()> {
        let bytes = self.pcm.len() as u32 * 2;
        let mut out = Vec::with_capacity(44 + bytes as usize);
        out.extend_from_slice(b"RIFF");
        out.extend_from_slice(&(36 + bytes).to_le_bytes());
        out.extend_from_slice(b"WAVEfmt ");
        out.extend_from_slice(&16u32.to_le_bytes());
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&RATE.to_le_bytes());
        out.extend_from_slice(&(RATE * 2).to_le_bytes());
        out.extend_from_slice(&2u16.to_le_bytes());
        out.extend_from_slice(&16u16.to_le_bytes());
        out.extend_from_slice(b"data");
        out.extend_from_slice(&bytes.to_le_bytes());
        for s in &self.pcm {
            out.extend_from_slice(&((s * 32768.0) as i16).to_le_bytes());
        }
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(path, out)
    }

    pub fn flush_tail(&mut self) {
        self.stop_prefetch.store(true, Ordering::Release);
        if self.released_at.is_none() {
            self.released_at = Some(Instant::now());
        }
        if self.pcm.len() > self.from {
            self.submit(self.pcm.len(), false);
        }
    }

    /// 收尾，本地认得太慢或失败时让云端接手，谁先好用谁；已经认出来、只是整理慢时不发录音，多等一会儿就给原话。`alive` 返回 false 表示用户已经取消，不再把录音发出去。
    pub fn finish_or_cloud(self, dict: Arc<Dict>, how: Finish, alive: impl Fn() -> bool) -> Result<Outcome, String> {
        if !how.deep || !how.cloud.fallback() || self.pcm.is_empty() {
            return self.finish(&dict, &how);
        }
        enum Side {
            /// 已经认出来，开始整理。里面是不整理时要交付的原话。
            Heard(Box<Outcome>),
            Local(Result<Outcome, LocalFail>),
            Cloud(Result<Vec<(String, bool)>, String>, u64),
        }
        let tapped = Instant::now().checked_sub(Duration::from_millis(how.waited_ms)).unwrap_or_else(Instant::now);
        let audio = Duration::from_secs_f64(self.pcm.len() as f64 / RATE as f64);
        let mut handoff = Handoff::new(how.cloud.patience(audio), how.cloud.grace(audio));
        let mut pcm = Some(self.pcm.clone());
        let cancelled = self.cancelled.clone();
        let mut cloud = Some(how.cloud.clone());
        let style = how.style.as_str().to_string();
        let (tx, rx) = mpsc::channel();
        let local = tx.clone();
        let local_dict = dict.clone();
        set_work_stage(1);
        std::thread::spawn(move || {
            let heard = |out: &Outcome| {
                let _ = local.send(Side::Heard(Box::new(out.clone())));
            };
            let _ = local.send(Side::Local(self.finish_noting(&local_dict, &how, true, heard)));
        });
        let mut heard: Option<(Box<Outcome>, Instant)> = None;
        let mut local_ok: Option<Outcome> = None;
        let mut local_fail: Option<LocalFail> = None;
        let mut cloud_ok: Option<(Vec<(String, bool)>, u64)> = None;
        loop {
            let deadline = handoff.next_deadline();
            let received = match deadline {
                Some(d) => rx.recv_timeout(d.saturating_sub(tapped.elapsed())),
                None => rx.recv().map_err(|_| mpsc::RecvTimeoutError::Disconnected),
            };
            let action = match received {
                Ok(Side::Heard(out)) => {
                    heard = Some((out, Instant::now()));
                    handoff.on(HandoffEvent::AsrReady, tapped.elapsed())
                }
                Ok(Side::Local(Ok(out))) => {
                    local_ok = Some(out);
                    handoff.on(HandoffEvent::LocalDone, tapped.elapsed())
                }
                Ok(Side::Local(Err(fail))) => {
                    let has_partial = fail.partial.is_some();
                    local_fail = Some(fail);
                    handoff.on(HandoffEvent::LocalFailed { has_partial }, tapped.elapsed())
                }
                Ok(Side::Cloud(got, ms)) => {
                    let non_empty = match got {
                        Ok(segments) if !segments.is_empty() => {
                            cloud_ok = Some((segments, ms));
                            true
                        }
                        _ => false,
                    };
                    let act = handoff.on(HandoffEvent::CloudDone { non_empty }, tapped.elapsed());
                    if !non_empty && matches!(act, HandoffAction::Wait) && !cancelled.load(Ordering::Acquire) {
                        set_work_stage(1);
                    }
                    act
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    let elapsed = deadline.map_or_else(|| tapped.elapsed(), |d| tapped.elapsed().max(d));
                    if !alive() {
                        handoff.on(HandoffEvent::Cancel, elapsed)
                    } else {
                        handoff.on(HandoffEvent::Tick, elapsed)
                    }
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => return Err("识别线程已退出".into()),
            };
            match action {
                HandoffAction::Wait => {}
                HandoffAction::StartCloud { .. } => {
                    if !alive() {
                        handoff.on(HandoffEvent::Cancel, tapped.elapsed());
                        cancelled.store(true, Ordering::Release);
                        return Err("已取消".into());
                    }
                    if let (Some(cloud), Some(pcm)) = (cloud.take(), pcm.take()) {
                        set_work_stage(3);
                        let cloud_tx = tx.clone();
                        std::thread::spawn(move || {
                            let t = Instant::now();
                            let got = cloud.whole(&pcm);
                            let _ = cloud_tx.send(Side::Cloud(got, t.elapsed().as_millis() as u64));
                        });
                    }
                }
                HandoffAction::GiveUpPolish => {
                    cancelled.store(true, Ordering::Release);
                    let (mut out, since) = heard.take().expect("GiveUpPolish requires Heard");
                    out.polish_ms = since.elapsed().as_millis() as u64;
                    out.polish_chunks = vec![ChunkTrace::gave_up(&out.text)];
                    if out.note.is_empty() {
                        out.note = TOO_SLOW.into();
                    }
                    return Ok(*out);
                }
                HandoffAction::UseLocal => return Ok(local_ok.take().expect("UseLocal requires Outcome")),
                HandoffAction::UseCloud { reason, after_ms } => {
                    cancelled.store(true, Ordering::Release);
                    let (segments, ms) = cloud_ok.take().expect("UseCloud requires segments");
                    let faithful = pipeline::cloud(&dict, &segments);
                    let raw = segments.iter().map(|s| s.0.as_str()).collect::<Vec<_>>().join(" ");
                    return Ok(Outcome {
                        text: dict.snippet(&raw).unwrap_or_else(|| faithful.text.clone()),
                        raw,
                        faithful: faithful.text,
                        segments: segments.len(),
                        pieces: segments.into_iter().map(|s| s.0).collect(),
                        style,
                        audio_ms: audio.as_millis() as u64,
                        asr_ms: ms,
                        asr_wait_ms: after_ms + ms,
                        piece_ms: vec![ms],
                        asr_backend: cloud_asr::BACKEND.into(),
                        cloud: Some(CloudNote { why: reason.as_str(), ms, after_ms }),
                        ..Default::default()
                    });
                }
                HandoffAction::DeliverPartialOrFail { .. } => {
                    return local_fail.take().expect("DeliverPartialOrFail requires LocalFail").into_result();
                }
                HandoffAction::Cancelled => {
                    cancelled.store(true, Ordering::Release);
                    return Err("已取消".into());
                }
            }
        }
    }

    pub fn finish(self, dict: &Dict, how: &Finish) -> Result<Outcome, String> {
        self.finish_noting(dict, how, false, |_| {}).or_else(LocalFail::into_result)
    }

    /// 同 [`Dictation::finish`]；认完、开始整理之前把原话交给 `heard`。
    /// `allow_cloud` 为真时，若补认后仍有缺段则带着已有部分文字返回 `Err(LocalFail)`，让 `finish_or_cloud` 立即转云端。
    fn finish_noting(
        mut self,
        dict: &Dict,
        how: &Finish,
        allow_cloud: bool,
        heard: impl FnOnce(&Outcome),
    ) -> Result<Outcome, LocalFail> {
        set_work_stage(1);
        let released = self.released_at.unwrap_or_else(Instant::now);
        let audio_ms = self.pcm.len() as u64 * 1000 / RATE as u64;
        if self.pcm.len() > self.from {
            self.submit(self.pcm.len(), false);
        }
        let mut results: Vec<(usize, usize, bool, Decoded)> = std::mem::take(&mut self.parts)
            .into_iter()
            .map(|Part { start, end, rx, overlapped, got }| {
                let decoded = got.unwrap_or_else(|| rx.recv().unwrap_or_else(|_| Err("识别线程已退出".into())));
                (start, end, overlapped, decoded)
            })
            .collect();
        // 对失败段用原声范围补认一次，放回原位，顺序与重叠去重保持一致。
        for (start, end, _, decoded) in &mut results {
            if decoded.is_err() && !self.cancelled.load(Ordering::Acquire) && *start < *end && *end <= self.pcm.len() {
                let (reply, rx) = mpsc::channel();
                let _ = self.jobs.send(Job::Decode {
                    pcm: self.pcm[*start..*end].to_vec(),
                    live: false,
                    model_path: self.model_path.clone(),
                    enqueued_at: Instant::now(),
                    cancelled: self.cancelled.clone(),
                    reply,
                });
                *decoded = rx.recv().unwrap_or_else(|_| Err("识别线程已退出".into()));
            }
        }
        let mut segments = Vec::new();
        let mut pieces = Vec::new();
        let mut piece_ms = Vec::new();
        let mut asr_ms = 0u64;
        let mut load_ms = 0u64;
        let mut asr_queue_ms = 0u64;
        let mut max_gain = 0.0f32;
        let mut failed = None;
        let mut prev_failed = false;
        let mut asr_backend = String::new();
        let mut backends = Vec::new();
        for (_, _, overlapped, decoded) in results {
            match decoded {
                Ok(decoded) => {
                    load_ms += decoded.load_ms;
                    asr_queue_ms += decoded.queue_ms;
                    if let Some(piece) = decoded.piece {
                        backends.push(decoded.backend.clone());
                        if asr_backend.is_empty() || asr_backend == "lan_pc" || decoded.backend != "lan_pc" {
                            if asr_backend != decoded.backend {
                                asr_backend = decoded.backend.clone();
                            }
                        }
                        asr_ms += piece.ms;
                        piece_ms.push(piece.ms);
                        max_gain = max_gain.max(piece.gain_db);
                        pieces.push(piece.text.clone());
                        // 前一段仍缺段时，本段重叠区对着缺失段，不能拿去和更早的段做重叠去重。
                        segments.push((piece.text, overlapped && !prev_failed));
                        prev_failed = false;
                    }
                }
                Err(e) => {
                    failed = Some(e);
                    prev_failed = true;
                }
            }
        }
        let asr_wait_ms = released.elapsed().as_millis() as u64;
        let screen_chars = if self.screen_reads > 0 {
            self.screen.title.chars().count()
                + self.screen.before.chars().count()
                + self.screen.after.chars().count()
                + self.screen.visible.chars().count()
        } else {
            0
        };
        let gain_db = (max_gain * 10.0).round() / 10.0;
        let style = how.style.as_str().to_string();
        // 手动选了云端时，只要有一段是云端认的，就整段不再整理。
        let by_cloud = backends.contains(&cloud_asr::BACKEND.to_string());
        let faithful = if by_cloud { pipeline::cloud(dict, &segments) } else { pipeline::faithful(dict, &segments) };
        if by_cloud {
            asr_backend = cloud_asr::BACKEND.into();
        }
        if faithful.text.trim().is_empty() {
            return match failed {
                Some(err) => Err(LocalFail { err, partial: None }),
                None => Ok(Outcome {
                    screen_chars,
                    screen_ms: self.screen_ms,
                    screen_reads: self.screen_reads,
                    gain_db,
                    style,
                    audio_ms,
                    asr_ms,
                    asr_wait_ms,
                    load_ms,
                    asr_queue_ms,
                    piece_ms,
                    asr_backend,
                    ..Default::default()
                }),
            };
        }
        let mut out = Outcome {
            raw: segments.iter().map(|s| s.0.as_str()).collect::<Vec<_>>().join(" "),
            faithful: faithful.text.clone(),
            text: faithful.text.clone(),
            segments: pieces.len(),
            pieces,
            screen_chars,
            screen_ms: self.screen_ms,
            screen_reads: self.screen_reads,
            gain_db,
            style,
            audio_ms,
            asr_ms,
            asr_wait_ms,
            load_ms,
            asr_queue_ms,
            piece_ms,
            asr_backend,
            cloud: by_cloud.then_some(CloudNote { why: "manual", ms: asr_ms, after_ms: 0 }),
            ..Default::default()
        };
        if let Some(expansion)=dict.snippet(&out.raw) {
            out.text=expansion;
        } else if let Some(err) = failed.as_ref().filter(|_| allow_cloud && !by_cloud) {
            out.note = "中间有一段没识别出来".into();
            return Err(LocalFail { err: err.clone(), partial: Some(out) });
        } else if how.deep && !by_cloud && !self.cancelled.load(Ordering::Acquire) {
            let screen = self.screen_text(&faithful.text);
            let ask = how.ask(dict, faithful, screen);
            if ask.api.ready() {
                if failed.is_some() {
                    out.note = "中间有一段没识别出来".into();
                }
                heard(&out);
                let t = Instant::now();
                set_work_stage(2);
                let (polished, usage) = std::mem::take(&mut self.rolling).finish(&ask);
                out.polish_ms = t.elapsed().as_millis() as u64;
                out.polish_chunks = polished.chunks;
                out.polished = !polished.used_fallback;
                out.text = polished.text;
                out.guard_reasons = polished.guard_reasons;
                out.usage = usage;
                if polished.used_fallback {
                    out.note = if polished.note.starts_with("最后") { polished.note } else { "没整理成，先给你原话".into() };
                }
            } else {
                out.note = "没填 DeepSeek Key，先给你原话".into();
            }
        }
        if failed.is_some() {
            out.note = "中间有一段没识别出来".into();
        }
        Ok(out)
    }
}

impl Drop for Dictation {
    fn drop(&mut self) {
        self.stop_prefetch.store(true, Ordering::Release);
        self.cancelled.store(true, Ordering::Release);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn start(mut run: impl FnMut(&mut (), &[f32]) -> Result<String, String> + Send + 'static) -> Sender<Job> {
        start_cut(move |r, pcm| run(r, pcm).map_err(Failure::from))
    }

    fn start_cut(run: impl FnMut(&mut (), &[f32]) -> Result<String, Failure> + Send + 'static) -> Sender<Job> {
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || worker(rx, |_| Ok(()), |_, _| {}, |_, _| Ok(None), |_| "local", run));
        tx
    }

    fn voice(seconds: usize) -> Vec<i16> {
        (0..seconds * 16000).map(|i| ((i as f32 * 0.09).sin() * 6000.0) as i16).collect()
    }

    #[test]
    fn saved_wav_keeps_the_raw_samples() {
        let mut d = Dictation::new(start(|_, _| Ok(String::new())));
        let samples = [0i16, 1, -1, 12345, i16::MAX, i16::MIN];
        d.push(&samples);
        let path = std::env::temp_dir().join(format!("valley-wav-{}.wav", std::process::id()));
        d.save_wav(&path).unwrap();
        let b = std::fs::read(&path).unwrap();
        let _ = std::fs::remove_file(&path);
        let back: Vec<i16> = b[44..].chunks_exact(2).map(|x| i16::from_le_bytes([x[0], x[1]])).collect();
        assert_eq!(back, samples);
        assert_eq!(u32::from_le_bytes([b[40], b[41], b[42], b[43]]), 12);
    }

    #[test]
    fn long_dictation_is_decoded_while_still_talking() {
        let mut n = 0;
        let tx = start(move |_, _| {
            n += 1;
            Ok(format!("第{n}段"))
        });
        let mut d = Dictation::new(tx);
        for _ in 0..3 {
            let mut chunk = voice(15);
            chunk.extend([0i16; 12800]);
            chunk.chunks(1600).for_each(|c| d.push(c));
        }
        assert!(d.parts.len() >= 2, "{}", d.parts.len());
        assert!(d.pcm.len() - d.from < 22 * 16000);
        let out = d.finish(&Dict::default(), &Finish::default()).unwrap();
        assert_eq!(out.pieces, vec!["第1段", "第2段", "第3段"], "{out:?}");
        assert!(out.text.contains('1') && out.text.contains('3'), "{out:?}");
        assert!(!out.polished && out.note.is_empty());
    }

    #[test]
    fn silence_yields_no_text_and_no_error() {
        let mut d = Dictation::new(start(|_, _| Ok("幻听".into())));
        d.push(&[0; 32000]);
        assert_eq!(d.finish(&Dict::default(), &Finish::default()).unwrap().text, "");
    }

    #[test]
    fn missing_key_keeps_the_words_and_says_so() {
        let mut d = Dictation::new(start(|_, _| Ok("明天下午开会".into())));
        d.push(&voice(2));
        let out = d.finish(&Dict::default(), &Finish { deep: true, ..Default::default() }).unwrap();
        assert!(out.text.contains("明天下午开会") && out.note.contains("Key"), "{out:?}");
    }

    #[test]
    fn failed_audio_replays_and_expands_without_polish() {
        let fail=Arc::new(AtomicBool::new(true));
        let offline=fail.clone();
        let mut d=Dictation::new(start(move |_,_| if offline.load(Ordering::SeqCst) {
            Err("模拟失败".into())
        } else {Ok("我的邮箱。".into())}));
        d.push(&voice(2));
        let mut retry=d.retry_copy().unwrap();
        assert!(d.finish(&Dict::default(),&Finish::default()).is_err());
        fail.store(false,Ordering::SeqCst);
        let mut file=valley_text::dict::WordsFile::default();
        valley_store::words::save_snippet(&mut file,None,vec!["我的邮箱".into()],"x\n  y".into(),"phone").unwrap();
        retry.flush_tail();
        let out=retry.finish(&Dict::from_words(&file),&Finish{deep:true,..Default::default()}).unwrap();
        assert_eq!(out.text,"x\n  y");
        assert!(out.note.is_empty() && out.polish_chunks.is_empty());
        let mut long=Dictation::new(start(|_,_|Ok(String::new())));
        long.pcm.resize(120*16000+1,0.0);
        assert!(long.retry_copy().is_none());
    }

    fn with_cloud(url: String, after_ms: u64) -> Finish {
        let cloud = CloudAsr { key: "k".into(), after_ms, url: Some(url), ..Default::default() };
        Finish { deep: true, cloud, ..Default::default() }
    }

    #[test]
    fn slow_local_hands_over_to_cloud_without_polish() {
        let (url, seen) = cloud_asr::fake_server(200, r#"{"text":"嗯，云端认的。"}"#, Duration::ZERO);
        let slow = || {
            let mut d = Dictation::new(start(|_, _| {
                std::thread::sleep(Duration::from_millis(900));
                Ok("本地认的".into())
            }));
            d.push(&voice(2));
            d
        };
        let out = slow().finish_or_cloud(Arc::default(), with_cloud(url.clone(), 100), || true).unwrap();
        assert_eq!((out.text.as_str(), out.asr_backend.as_str()), ("嗯，云端认的。", "cloud_qwen"));
        assert!(out.polish_chunks.is_empty() && out.note.is_empty(), "{out:?}");
        assert_eq!(out.cloud.unwrap().why, "slow");
        // 取消以后不再把录音发出去。
        assert!(slow().finish_or_cloud(Arc::default(), with_cloud(url.clone(), 100), || false).is_err());
        // 忠实听写不联网，再慢也等本地。
        let faithful = Finish { deep: false, ..with_cloud(url, 100) };
        assert!(slow().finish_or_cloud(Arc::default(), faithful, || true).unwrap().text.contains("本地"));
        assert_eq!(seen.lock().unwrap().len(), 1);
    }

    #[test]
    fn cloud_is_tried_when_local_fails_and_never_loses_the_local_answer() {
        let (ok, _) = cloud_asr::fake_server(200, r#"{"text":"云端认的"}"#, Duration::ZERO);
        let (bad, _) = cloud_asr::fake_server(500, "{}", Duration::ZERO);
        let broken = || {
            let mut d = Dictation::new(start(|_, _| Err("坏了".into())));
            d.push(&voice(2));
            d
        };
        let out = broken().finish_or_cloud(Arc::default(), with_cloud(ok, 60_000), || true).unwrap();
        assert_eq!((out.text.as_str(), out.cloud.unwrap().why), ("云端认的", "failed"));
        assert_eq!(broken().finish_or_cloud(Arc::default(), with_cloud(bad.clone(), 60_000), || true).unwrap_err(), "坏了");
        let mut d = Dictation::new(start(|_, _| {
            std::thread::sleep(Duration::from_millis(600));
            Ok("本地认的".into())
        }));
        d.push(&voice(2));
        assert!(d.finish_or_cloud(Arc::default(), with_cloud(bad, 50), || true).unwrap().text.contains("本地"));
    }

    #[test]
    fn stuck_polish_gives_the_heard_words_and_keeps_audio_on_the_phone() {
        let (cloud, seen) = cloud_asr::fake_server(200, r#"{"text":"云端认的"}"#, Duration::ZERO);
        let (stuck, _) = cloud_asr::fake_server(200, "{}", Duration::from_secs(20));
        let mut d = Dictation::new(start(|_, _| Ok("本地认的".into())));
        d.push(&voice(2));
        let how = Finish { base: stuck, key: "k".into(), model: "m".into(), ..with_cloud(cloud, 400) };
        let t = Instant::now();
        let out = d.finish_or_cloud(Arc::default(), how, || true).unwrap();
        assert!(t.elapsed() < Duration::from_secs(2), "{:?}", t.elapsed());
        assert!(out.text.contains("本地认的") && !out.polished && out.cloud.is_none(), "{out:?}");
        assert!(out.note == TOO_SLOW && out.polish_chunks[0].used_fallback, "{out:?}");
        assert!(seen.lock().unwrap().is_empty());
    }

    #[test]
    fn a_failed_decode_is_reported_not_swallowed() {
        let mut d = Dictation::new(start(|_, _| Err("坏了".into())));
        d.push(&voice(2));
        assert_eq!(d.finish(&Dict::default(), &Finish::default()).unwrap_err(), "坏了");
    }

    #[test]
    fn a_cut_short_decode_retries_then_keeps_what_it_heard() {
        let once = |results: Vec<Result<String, Failure>>| {
            let mut left = results.into_iter();
            let mut d = Dictation::new(start_cut(move |_, _| left.next().unwrap()));
            d.push(&voice(2));
            d.finish(&Dict::default(), &Finish::default()).unwrap().pieces
        };
        assert_eq!(once(vec![Err(Failure::Cut("前半句".into())), Ok("前半句后半句".into())]), ["前半句后半句"]);
        assert_eq!(once(vec![Err(Failure::Cut("前半句".into())), Err(Failure::Cut("前".into()))]), ["前半句"]);
    }

    #[test]
    fn outcome_records_process_metrics_and_screen_stats_without_raw_screen() {
        let mut d = Dictation::new(start(|_, _| Ok("我们测试一下读屏".into())));
        d.push_screen(
            ScreenText {
                title: "微信".into(),
                before: "上文内容".into(),
                after: String::new(),
                visible: "第一行\n密码 hunter2\n第二行".into(),
            },
            120,
        );
        d.push_screen(
            ScreenText {
                title: "微信".into(),
                before: "上文更新".into(),
                after: String::new(),
                visible: "第二行\n第三行".into(),
            },
            95,
        );
        d.push(&voice(2));
        let out = d.finish(&Dict::default(), &Finish { style: PolishStyle::Chat, ..Default::default() }).unwrap();
        assert_eq!(out.pieces, vec!["我们测试一下读屏"]);
        assert_eq!(out.segments, 1);
        assert_eq!(out.style, "chat");
        assert_eq!(out.screen_reads, 2);
        assert_eq!(out.screen_ms, 95);
        assert!(out.screen_chars > 10, "{out:?}");
        let serialized = serde_json::to_string(&out).unwrap();
        assert!(!serialized.contains("hunter2") && !serialized.contains("第一行"), "{serialized}");
    }

    #[test]
    fn flush_tail_submits_before_screen_arrives_and_keeps_both() {
        let mut d = Dictation::new(start(|_, _| Ok("测试并行尾段".into())));
        d.push(&voice(2));
        d.flush_tail();
        assert_eq!(d.parts.len(), 1);
        assert_eq!(d.from, d.pcm.len());
        d.push_screen(
            ScreenText {
                title: "QQ".into(),
                before: "上文".into(),
                after: String::new(),
                visible: "屏幕上的一段参考文字".into(),
            },
            180,
        );
        let out = d.finish(&Dict::default(), &Finish::default()).unwrap();
        assert_eq!(out.segments, 1);
        assert_eq!(out.screen_reads, 1);
        assert!(out.screen_chars > 5);
    }

    fn tone(seconds: usize, hz: f32) -> Vec<i16> {
        let step = std::f32::consts::TAU * hz / RATE as f32;
        (0..seconds * RATE as usize)
            .map(|i| ((i as f32 * step).sin() * 6000.0) as i16)
            .collect()
    }

    /// 用中间 1 秒的过零率区分第 1/2/3 段音频（不受 75 Hz 高通与首尾 160 ms 静音填充影响）。
    fn segment_id(pcm: &[f32]) -> usize {
        let mid = pcm.len() / 2;
        let half = (RATE as usize / 2).min(mid);
        let slice = &pcm[mid - half..mid + half];
        let crossings = slice.windows(2).filter(|w| w[0] <= 0.0 && w[1] > 0.0).count();
        let hz = crossings as f32 * RATE as f32 / slice.len().max(1) as f32;
        if hz < 450.0 {
            1
        } else if hz < 900.0 {
            2
        } else {
            3
        }
    }

    fn push_three_segments(d: &mut Dictation) {
        for hz in [300.0f32, 650.0, 1200.0] {
            let mut chunk = tone(15, hz);
            chunk.extend([0i16; 12800]);
            chunk.chunks(1600).for_each(|c| d.push(c));
        }
    }

    #[test]
    fn middle_segment_retry_succeeds_in_order_with_overlap_dedup() {
        let seg2_calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let seg2_c = seg2_calls.clone();
        let tx = start(move |_, pcm| match segment_id(pcm) {
            1 => Ok("今天早上天气很好".into()),
            2 => {
                // decode_piece 单次任务失败时会依次尝试增强和原音共 2 遍，第 3 遍起代表收尾补认。
                if seg2_c.fetch_add(1, Ordering::SeqCst) < 2 {
                    Err("中段临时失败".into())
                } else {
                    Ok("天气很好然后我去开会".into())
                }
            }
            _ => Ok("我去开会下午写代码".into()),
        });
        let (ok_cloud, seen) = cloud_asr::fake_server(200, r#"{"text":"云端结果"}"#, Duration::ZERO);
        let mut d = Dictation::new(tx);
        push_three_segments(&mut d);
        let out = d.finish_or_cloud(Arc::default(), with_cloud(ok_cloud, 60_000), || true).unwrap();
        assert_eq!(out.pieces, vec!["今天早上天气很好", "天气很好然后我去开会", "我去开会下午写代码"]);
        assert_eq!(out.text, "今天早上天气很好然后我去开会下午写代码");
        assert!(!out.note.contains("没识别"), "{out:?}");
        assert!(out.cloud.is_none());
        assert!(seen.lock().unwrap().is_empty());
        assert!(seg2_calls.load(Ordering::SeqCst) >= 3);
    }

    #[test]
    fn middle_segment_retry_still_fails_hands_over_to_cloud() {
        let seg2_calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let seg2_c = seg2_calls.clone();
        let tx = start(move |_, pcm| match segment_id(pcm) {
            1 => Ok("第一段内容".into()),
            2 => {
                seg2_c.fetch_add(1, Ordering::SeqCst);
                Err("中段一直失败".into())
            }
            _ => Ok("第三段内容".into()),
        });
        let (ok_cloud, seen) = cloud_asr::fake_server(200, r#"{"text":"云端完整识别结果"}"#, Duration::ZERO);
        let mut d = Dictation::new(tx);
        push_three_segments(&mut d);
        let out = d.finish_or_cloud(Arc::default(), with_cloud(ok_cloud, 60_000), || true).unwrap();
        assert_eq!(out.text, "云端完整识别结果");
        assert_eq!(out.asr_backend, cloud_asr::BACKEND);
        assert_eq!(out.cloud.as_ref().map(|c| c.why), Some("failed"));
        assert!(!seen.lock().unwrap().is_empty());
        assert!(seg2_calls.load(Ordering::SeqCst) >= 4, "failed segment should be retried once before cloud");
    }

    #[test]
    fn middle_segment_local_and_cloud_both_fail_keeps_local_partial() {
        let make = || {
            let tx = start(|_, pcm| match segment_id(pcm) {
                1 => Ok("第一段内容".into()),
                2 => Err("中段一直失败".into()),
                _ => Ok("第三段内容".into()),
            });
            let mut d = Dictation::new(tx);
            push_three_segments(&mut d);
            d
        };
        let (bad_cloud, _) = cloud_asr::fake_server(500, "{}", Duration::ZERO);
        let out = make().finish_or_cloud(Arc::default(), with_cloud(bad_cloud, 60_000), || true).unwrap();
        assert!(out.text.contains("第一段内容") && out.text.contains("第三段内容"), "{out:?}");
        assert_eq!(out.note, "中间有一段没识别出来");
        assert!(out.cloud.is_none());

        let (empty_cloud, _) = cloud_asr::fake_server(200, r#"{"text":""}"#, Duration::ZERO);
        let out = make().finish_or_cloud(Arc::default(), with_cloud(empty_cloud, 60_000), || true).unwrap();
        assert!(out.text.contains("第一段内容") && out.text.contains("第三段内容"), "{out:?}");
        assert_eq!(out.note, "中间有一段没识别出来");
        assert!(out.cloud.is_none());
    }

    #[test]
    fn middle_segment_failure_in_faithful_mode_never_calls_cloud() {
        let seg2_calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let seg2_c = seg2_calls.clone();
        let tx = start(move |_, pcm| match segment_id(pcm) {
            1 => Ok("第一段忠实".into()),
            2 => {
                seg2_c.fetch_add(1, Ordering::SeqCst);
                Err("中段失败".into())
            }
            _ => Ok("第三段忠实".into()),
        });
        let (ok_cloud, seen) = cloud_asr::fake_server(200, r#"{"text":"不应调用云端"}"#, Duration::ZERO);
        let mut d = Dictation::new(tx);
        push_three_segments(&mut d);
        let faithful = Finish { deep: false, ..with_cloud(ok_cloud, 60_000) };
        let out = d.finish_or_cloud(Arc::default(), faithful, || true).unwrap();
        assert!(out.text.contains("第一段忠实") && out.text.contains("第三段忠实"), "{out:?}");
        assert_eq!(out.note, "中间有一段没识别出来");
        assert!(seen.lock().unwrap().is_empty());
        assert!(seg2_calls.load(Ordering::SeqCst) >= 4);
    }

    #[test]
    fn middle_segment_failure_when_cancelled_never_calls_cloud() {
        let tx = start(|_, pcm| match segment_id(pcm) {
            1 => Ok("第一段".into()),
            2 => Err("中段失败".into()),
            _ => Ok("第三段".into()),
        });
        let (ok_cloud, seen) = cloud_asr::fake_server(200, r#"{"text":"取消后不应发录音"}"#, Duration::ZERO);
        let mut d = Dictation::new(tx);
        push_three_segments(&mut d);
        let res = d.finish_or_cloud(Arc::default(), with_cloud(ok_cloud, 60_000), || false);
        assert!(res.is_err());
        assert!(seen.lock().unwrap().is_empty());
    }

    #[test]
    fn rolling_polish_never_skips_over_failed_middle_segment() {
        let (deep_url, seen) = cloud_asr::fake_server(
            200,
            r#"{"choices":[{"message":{"content":"第一段已经整理好了。"}}]}"#,
            Duration::ZERO,
        );
        let tx = start(|_, pcm| match segment_id(pcm) {
            1 => Ok("第一段这里说满三十多个字用于触发边说边整理功能，这是第一句。第二句也说完了。".into()),
            2 => Err("中段失败".into()),
            _ => Ok("第三段绝不应越过缺段进入提前整理标记XYZ。".into()),
        });
        let mut d = Dictation::new(tx);
        let how = Finish { deep: true, base: deep_url, key: "k".into(), model: "m".into(), ..Default::default() };
        d.polish_ahead(how, Arc::default());
        push_three_segments(&mut d);
        // 等待已提交分段的后台识别完成，再触发几次 roll()。
        for _ in 0..20 {
            std::thread::sleep(Duration::from_millis(10));
            d.roll();
        }
        let reqs = seen.lock().unwrap();
        assert!(
            reqs.iter().all(|r| !r.contains("XYZ")),
            "rolling polish must not include segments after a failed middle segment: {reqs:?}"
        );
    }
}
