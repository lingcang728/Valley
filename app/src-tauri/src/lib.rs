//! 山谷 Valley 常驻核心：
//! - 三层零掉线全局热键（WH_KEYBOARD_LL + Raw Input 监控兜底 + RegisterHotKey 内核兜底），任意界面（含无输入框、桌面、全屏、高权限窗口）随时一按即唤。
//! - 轻声语音 DSP 预处理（75Hz 高通 + 语音感知自适应响度归一化 + 软限幅 + 首尾静音缓冲 + 70ms 尾音保护）。
//! - 长口述按停顿切段（带 1.2 秒重叠）边录边识别；整理模式松键后整段发云端（DeepSeek）。
//! - 零阻塞极速上屏：剪贴板粘贴后立即隐藏胶囊并后台按序列号安全还原剪贴板（交付延迟 ~18ms）。
//! - 纠错学习：粘贴后后台观察 60 秒，两个字以上的更正第一次就入词典（规则见 docs/decisions.md「学词」）。

pub mod audio;
pub mod config;
mod context;
mod decode;
pub mod dict;
pub mod engine;
pub mod history;
pub mod learn;
#[cfg(test)]
mod perf;
pub mod polish;
mod shake;
pub use valley_text::{pipeline, text};
#[cfg(windows)]
pub mod win;

use std::io::Write;
use std::sync::atomic::{AtomicU64, Ordering};
use crossbeam_channel::{self as mpsc, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::Serialize;
use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Manager, RunEvent};

use audio::Cut;
use decode::{Decoder, Pending};
use engine::Style;
use config::{Mode, Trigger};
use win::{Focus, Key};

/// 按住模式下短于这个时长当误触，不识别。
const MIN_HOLD: Duration = Duration::from_millis(280);
/// 结束录音前多采 70ms 尾音，避免 WASAPI 缓冲截断最后一个字的辅音。
const TAIL_CAPTURE_MS: u64 = 70;

/// 胶囊窗口显示什么。前端收到的是小写字符串（`capsule/main.tsx` 的 `CapsuleState`）。
#[derive(Serialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
enum CapsuleState {
    #[default]
    Hidden,
    Listening,
    Working,
    Ball,
    Card,
    Error,
    Toast,
}

#[derive(Serialize, Clone, Default)]
struct Capsule {
    state: CapsuleState,
    text: String,
    note: String,
}

struct Offer {
    id: u64,
    window: isize,
    field: Option<Vec<i32>>,
}

enum Ev {
    Hide(u64),
    Learned(isize, learn::Note),
    BallStart(Instant, u64),
    BallDismiss(u64),
    Key(Key, Instant),
    CapsuleCancel,
    CapsuleDone(Instant),
}

struct Shared {
    /// 最近一次最终交付的文字：结果卡片复制、粘贴上一条都用它。
    last: Mutex<String>,
    /// 胶囊状态代号，防止延时隐藏误关新状态。
    generation: AtomicU64,
    panel: AtomicU64,
    // 可拖动的键盘胶囊和结果条只接受本次显示的指令。
    capsule_drag: AtomicU64,
    /// 发给主控线程的事件通道。
    ev_tx: mpsc::Sender<Ev>,
}

static NEXT_SESSION: AtomicU64 = AtomicU64::new(1);

fn capsule_hwnd(app: &AppHandle) -> Option<isize> {
    app.get_webview_window("capsule")
        .and_then(|w| w.hwnd().ok())
        .map(|h| h.0 as isize)
}

fn placement(c: &Capsule, active: u64, g: u64) -> (win::Placement, u64) {
    match c.state {
        CapsuleState::Ball => (win::Placement::Center, g),
        CapsuleState::Working => (win::Placement::Stay, active),
        CapsuleState::Listening if active != 0 => (win::Placement::Stay, active),
        _ if active != 0 => (win::Placement::NearOverlay, 0),
        _ => (win::Placement::Bottom, 0),
    }
}

// 32 高，左右各 32，中间 156，间距 6。只留 4 像素边距。
const CAPSULE_SIZE: (f64, f64) = (240., 40.);
const BALL_SIZE: (f64, f64) = (60., 60.);
/// 摇鼠标后等一小会儿再出球，避免甩动途中就弹。
const BALL_DELAY: Duration = Duration::from_millis(100);

fn panel_size(expanded: bool) -> (f64, f64) {
    if expanded { (456., 228.) } else { (324., 76.) }
}

/// Typeless 在后台跟录（用户 2026-12-15 定）：保存听写历史、本机又装了 Typeless 时，两边共用说话键，
/// 历史页 / 洞察页攒双录对照，山谷拦下 Typeless 晚到的粘贴。
fn shadow_typeless(cfg: &config::Config) -> bool {
    cfg.keep_history && history::typeless_installed()
}

fn show(app: &AppHandle, near: isize, c: Capsule) -> u64 {
    show_overlay(app, near, c)
}

fn show_overlay(app: &AppHandle, near: isize, c: Capsule) -> u64 {
    let g = app.state::<Arc<Shared>>().generation.fetch_add(1, Ordering::SeqCst) + 1;
    #[derive(Clone, Serialize)]
    struct View {
        #[serde(flatten)]
        content: Capsule,
        orb: u64,
        generation: u64,
        floating: bool,
        drag_id: u64,
    }
    let (mut place, orb) = placement(&c, win::ORB.load(Ordering::Acquire), g);
    let keyboard = orb == 0 && matches!(c.state, CapsuleState::Listening | CapsuleState::Working);
    let shared = app.state::<Arc<Shared>>();
    // 极快的第二次点击也要先把原生窗口摆好。处理中保留原拖动 ID。
    let initial = keyboard && c.state == CapsuleState::Listening;
    if matches!(c.state, CapsuleState::Error | CapsuleState::Toast | CapsuleState::Card) && shared.capsule_drag.load(Ordering::Acquire) != 0 {
        place = win::Placement::NearOverlay;
    }
    if initial || !keyboard {
        shared.capsule_drag.store(if initial { g } else { 0 }, Ordering::Release);
    }
    let drag_id = shared.capsule_drag.load(Ordering::Acquire);
    let floating = place == win::Placement::NearOverlay;
    let panel = c.state == CapsuleState::Card;
    app.state::<Arc<Shared>>().panel.store(if panel { g } else { 0 }, Ordering::Release);
    win::ORB.store(orb, Ordering::Release);
    // 键盘录音、识别和整理共用固定窗口，拖走以后不会被进度消息拉回原位。
    let (w, h) = match c.state {
        CapsuleState::Ball => BALL_SIZE,
        CapsuleState::Card => panel_size(false),
        CapsuleState::Error | CapsuleState::Toast if floating => ((c.text.chars().count() as f64 * 15. + 82.).clamp(148., 388.), 48.),
        CapsuleState::Error => (448.0, 96.0),
        CapsuleState::Toast => (432.0, 88.0),
        _ => CAPSULE_SIZE,
    };
    let app_ui = app.clone();
    let _ = app.run_on_main_thread(move || {
        let state = app_ui.state::<Arc<Shared>>();
        if state.generation.load(Ordering::SeqCst) != g
            && !(initial && state.capsule_drag.load(Ordering::Acquire) == g) { return; }
        if let (Some(hwnd), Some(win_w)) = (capsule_hwnd(&app_ui), app_ui.get_webview_window("capsule")) {
            win::show_capsule(hwnd, near, w, h, win_w.scale_factor().unwrap_or(1.), place);
            let _ = app_ui.emit_to("capsule", "capsule", View { content: c, orb, generation: g, floating, drag_id });
        }
    });
    g
}

fn hide(app: &AppHandle) {
    app.state::<Arc<Shared>>().panel.store(0, Ordering::Release);
    app.state::<Arc<Shared>>().capsule_drag.store(0, Ordering::Release);
    win::ORB.store(0, Ordering::Release);
    let g = app.state::<Arc<Shared>>().generation.fetch_add(1, Ordering::SeqCst) + 1;
    let _ = app.emit_to(
        "capsule",
        "capsule",
        Capsule {
            state: CapsuleState::Hidden,
            ..Default::default()
        },
    );
    let app_ui = app.clone();
    let _ = app.run_on_main_thread(move || {
        if app_ui.state::<Arc<Shared>>().generation.load(Ordering::SeqCst) != g { return; }
        if let Some(h) = capsule_hwnd(&app_ui) {
            win::hide_capsule(h);
        }
    });
}

fn hide_later(app: &AppHandle, g: u64, after: Duration) {
    if app.state::<Arc<Shared>>().panel.load(Ordering::Acquire) == g { return; }
    let app = app.clone();
    std::thread::spawn(move || {
        std::thread::sleep(after);
        send_ev(&app, Ev::Hide(g));
    });
}

fn show_toast(app: &AppHandle, near: isize, text: impl Into<String>, after: Duration) {
    let g = show(
        app,
        near,
        Capsule {
            state: CapsuleState::Toast,
            text: text.into(),
            note: String::new(),
        },
    );
    hide_later(app, g, after);
}

/// 学词提示。学会的词带「撤销」，多留几秒让人来得及点。
fn show_learned_toast(app: &AppHandle, near: isize, note: learn::Note) {
    let (note_field, after) = match &note.undo {
        Some((wrong, right)) => (format!("undo\u{1f}{wrong}\u{1f}{right}"), Duration::from_millis(5000)),
        None => (String::new(), Duration::from_millis(2600)),
    };
    let g = show(app, near, Capsule { state: CapsuleState::Toast, text: note.text, note: note_field });
    hide_later(app, g, after);
}

#[tauri::command]
fn undo_learned(app: AppHandle, wrong: String, right: String) -> Result<(), String> {
    let store = dict::undo_correction(&wrong, &right)?;
    let _ = app.emit("learned-updated", store);
    Ok(())
}

fn copy_to_clipboard(text: &str) -> bool {
    arboard::Clipboard::new()
        .and_then(|mut cb| cb.set_text(text.to_string()))
        .is_ok()
}

/// 极速无阻塞粘贴：写入剪贴板 → 12ms 后发 Ctrl+V → 立刻返回让胶囊秒隐；
/// 若 `restore` 为 true，后台线程 260ms 后按系统剪贴板序号校验无新复制再还原原剪贴板文字。
fn paste_text_fast(text: &str, restore: bool, valid: impl FnOnce() -> bool) -> Result<(), &'static str> {
    let mut cb = arboard::Clipboard::new().map_err(|_| "剪贴板打不开")?;
    let prev = if restore { cb.get_text().ok() } else { None };
    cb.set_text(text.to_string()).map_err(|_| "剪贴板写不进去")?;
    let seq_after = win::clipboard_seq();
    drop(cb);
    std::thread::sleep(Duration::from_millis(12));
    let sent = valid() && win::clipboard_seq() == seq_after && win::send_paste();
    if let Some(p) = prev {
        let expected = text.to_string();
        std::thread::Builder::new()
            .name("cb-restore".into())
            .spawn(move || {
                std::thread::sleep(Duration::from_millis(260));
                if win::clipboard_seq() != seq_after {
                    return;
                }
                if let Ok(mut cb2) = arboard::Clipboard::new() {
                    if cb2.get_text().ok().as_deref() == Some(expected.as_str()) {
                        let _ = cb2.set_text(p);
                    }
                }
            })
            .ok();
    }
    if sent { Ok(()) } else { Err("目标已变化或粘贴失败") }
}

/// 诊断开着时，把这段录音期间的说话键事件追加到 logs/keys.log（只有修饰键和说话事件，不含打出的字）。
fn log_keys(app: &AppHandle, why: &str) {
    let trace = win::take_key_trace();
    if let Some(dir) = diag_dir(app) {
        use std::io::Write;
        let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(dir.join("keys.log")) {
            let _ = writeln!(f, "{secs} {why}:{trace}");
        }
    }
}

/// 命令行诊断 `--screen-probe <口述>`：读一次前台窗口，打印统计（见 context::probe）。
pub fn screen_probe(chunk: &str) {
    println!("{}", context::probe(chunk));
}

fn log_latency(app: &AppHandle, line: serde_json::Value) {
    if let Ok(dir) = app.path().app_log_dir() {
        let _ = std::fs::create_dir_all(&dir);
        if let Ok(mut f) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(dir.join("latency.jsonl"))
        {
            let _ = writeln!(f, "{line}");
        }
    }
}

macro_rules! trace {
    ($($t:tt)*) => { if cfg!(debug_assertions) { eprintln!("[valley] {}", format!($($t)*)); } };
}

fn diag_dir(app: &AppHandle) -> Option<std::path::PathBuf> {
    let dir = app.path().app_log_dir().ok()?;
    if std::env::var_os("VALLEY_DIAG_DUMP").is_some() || dir.join("diag.on").exists() {
        Some(dir)
    } else {
        None
    }
}

fn write_wav(path: &std::path::Path, pcm: &[f32]) {
    let _ = std::fs::write(path, wav_bytes(pcm));
}

fn wav_bytes(pcm: &[f32]) -> Vec<u8> {
    let mut b = Vec::with_capacity(44 + pcm.len() * 2);
    let n = (pcm.len() * 2) as u32;
    b.extend_from_slice(b"RIFF");
    b.extend_from_slice(&(36 + n).to_le_bytes());
    b.extend_from_slice(b"WAVEfmt ");
    b.extend_from_slice(&[16, 0, 0, 0, 1, 0, 1, 0]);
    b.extend_from_slice(&16000u32.to_le_bytes());
    b.extend_from_slice(&32000u32.to_le_bytes());
    b.extend_from_slice(&[2, 0, 16, 0]);
    b.extend_from_slice(b"data");
    b.extend_from_slice(&n.to_le_bytes());
    for s in pcm {
        b.extend_from_slice(&((s.clamp(-1.0, 1.0) * 32767.0) as i16).to_le_bytes());
    }
    b
}

fn dump_wav(pcm: &[f32]) {
    if !cfg!(debug_assertions) {
        return;
    }
    write_wav(&std::env::temp_dir().join("valley-last.wav"), pcm);
}

fn vk_name_zh(vk: u32) -> String {
    match vk {
        0xA2 => "左 Ctrl".into(),
        0xA3 => "右 Ctrl".into(),
        0x11 => "Ctrl".into(),
        0xA4 => "左 Alt".into(),
        0xA5 => "右 Alt".into(),
        0x12 => "Alt".into(),
        0xA0 => "左 Shift".into(),
        0xA1 => "右 Shift".into(),
        0x10 => "Shift".into(),
        0x5B => "左 Win".into(),
        0x5C => "右 Win".into(),
        0x20 => "Space".into(),
        0x0D => "Enter".into(),
        0x09 => "Tab".into(),
        0x14 => "CapsLock".into(),
        0xC0 => "`".into(),
        0x70..=0x7B => format!("F{}", vk - 0x6F),
        0x30..=0x39 | 0x41..=0x5A => (vk as u8 as char).to_string(),
        _ => format!("键({vk:#X})"),
    }
}

fn format_keys(keys: &[u32]) -> String {
    if keys.is_empty() {
        return "未设置".into();
    }
    keys.iter().map(|&k| vk_name_zh(k)).collect::<Vec<_>>().join(" + ")
}

fn update_tray_tooltip(app: &AppHandle, cfg: &config::Config) {
    if let Some(tray) = app.tray_by_id("valley") {
        let action = if cfg.trigger == Trigger::Hold { "按住" } else { "按下" };
        let tip = format!("山谷 Valley · {action} {} 说话", format_keys(&cfg.talk_keys));
        let _ = tray.set_tooltip(Some(tip));
    }
}

struct Recording {
    /// 录音和处理期间一直拿着，`Recording` 丢掉（取消、收尾的任一出口）就放下 `BUSY`。
    busy: win::Busy,
    started: i64,
    raw_parts: Vec<String>,
    target: isize,
    field: Option<Vec<i32>>,
    from_ball: bool,
    screen: context::Snapshot,
    id: u64,
    cfg: config::Config,
    // After a failed live decode, leave the uncommitted range for the final pass.
    defer_tail: bool,
    t0: Instant,
    /// toggle 模式下，首次按下还没松开前为 true，用于区分 Ctrl+Alt+X 组合键。
    fresh: bool,
    /// 原采样率里已经被长口述分段识别消费掉的样本数。
    seg_start: usize,
    /// 同一时间最多一段在识别。收到成功结果之前保留原音、禁止推进游标。
    pending: Option<Pending>,
    next_cut: Instant,
    mic_open_ms: u128,
    /// 已分段识别并完成规则规范化+确定性词典替换的段落（用于 Esc 用原文或深度润色拼接）。
    committed_aliased: Vec<String>,
    /// 已分段命中的词典词。
    committed_hits: Vec<String>,
    /// 实际打开的麦克风设备名。
    mic_name: String,
    /// 前台窗口进程名（用于历史诊断归因）。
    focus_app: String,
    /// 本次录音触发过的最大轻声补偿增益（dB），写入日志便于追踪。
    max_gain_db: f32,
    /// 诊断模式（logs/diag.on 或 VALLEY_DIAG_DUMP 启用时）：留存最近一条完整原音。
    diag: bool,
    diag_rate: u32,
    diag_segs: Vec<serde_json::Value>,
    /// 正在识别的这一段开头带了多少上一段的样本（切段重叠，见 `audio::Cut::Audio`）。
    lead: usize,
    /// 上一段识别出的原文，用来去掉下一段开头的重复。
    last_raw: String,
}

struct Piece {
    text: String,
    ms: u64,
    gain_db: f32,
}

impl Recording {
    fn commit_segment(&mut self, result: decode::Outcome, consumed: usize) {
        // 开头重叠的部分上一段已经算过，游标只前进新的样本。
        let lead = std::mem::take(&mut self.lead).min(consumed);
        let consumed = consumed - lead;
        match result {
            Ok(Some(mut piece)) => {
                self.max_gain_db = self.max_gain_db.max(piece.gain_db);
                let seg = dict::with(|d| pipeline::segment(d, &self.last_raw, &piece.text, lead > 0));
                self.last_raw = std::mem::replace(&mut piece.text, seg.raw);
                let (aliased, hits) = (seg.aliased, seg.hits);
                if self.cfg.mode == Mode::Deep {
                    for h in &hits {
                        if !self.committed_hits.contains(h) {
                            self.committed_hits.push(h.clone());
                        }
                    }
                }
                if !aliased.is_empty() {
                    if self.cfg.keep_history { self.raw_parts.push(piece.text.clone()); }
                    if self.diag || self.cfg.keep_history {
                        let r = self.diag_rate.max(1) as f64;
                        self.diag_segs.push(serde_json::json!({
                            "kind": "segment",
                            "start_s": ((self.seg_start as f64 / r) * 100.0).round() / 100.0,
                            "end_s": (((self.seg_start + consumed) as f64 / r) * 100.0).round() / 100.0,
                            "asr_ms": piece.ms,
                            "gain_db": (piece.gain_db * 10.0).round() / 10.0,
                            "raw_asr": piece.text,
                            "aliased": aliased,
                        }));
                    }
                    if self.cfg.keep_history {
                        for h in &hits {
                            if !self.committed_hits.contains(h) {
                                self.committed_hits.push(h.clone());
                            }
                        }
                    }
                    self.committed_aliased.push(aliased);
                }
            }
            Ok(None) => {}
            Err(_) => {
                self.defer_tail = true;
                return;
            }
        }
        self.seg_start += consumed;
    }

    fn tick(&mut self, rec: &audio::Recorder, decoder: &Decoder) {
        if self.pending.is_some() { return; }
        let now = Instant::now();
        if self.defer_tail || now < self.next_cut || !decoder.ready() { return; }
        self.next_cut = now + Duration::from_millis(200);
        match rec.take_segment_if_ready(self.seg_start, self.diag) {
            Cut::Wait => {}
            Cut::Audio { samples, rate, lead } => {
                self.diag_rate = rate;
                self.lead = lead;
                self.pending = Some(decoder.submit(samples, rate, ASR_STYLE, [self.id, self.seg_start as u64]));
            }
        }
    }
}

/// 等识别或润色时，取消优先于同时到达的模型结果。Esc 要原文时仍等识别，跳过润色。
struct Finishing<'a> {
    events: &'a mpsc::Receiver<Ev>,
    esc_raw: bool,
    raw: bool,
}

#[derive(Debug)]
struct Cancelled;

impl Finishing<'_> {
    fn handle(&mut self, event: Ev) -> Result<(), Cancelled> {
        match event {
            Ev::Key(Key::Esc, _) if self.esc_raw => self.raw = true,
            Ev::Key(Key::Esc, _) | Ev::CapsuleCancel => return Err(Cancelled),
            _ => {}
        }
        Ok(())
    }

    fn capture_tail(&mut self, duration: Duration) -> Result<(), Cancelled> {
        let until = Instant::now() + duration;
        while let Ok(event) = self.events.recv_deadline(until) {
            self.handle(event)?;
        }
        Ok(())
    }

    fn wait<T>(&mut self, reply: &mpsc::Receiver<T>, polishing: bool) -> Result<Option<T>, Cancelled> {
        loop {
            if polishing && self.raw { return Ok(None); }
            mpsc::select_biased! {
                recv(self.events) -> event => self.handle(event.map_err(|_| Cancelled)?)?,
                recv(reply) -> result => return Ok(result.ok()),
            }
        }
    }

    fn decode(&mut self, pending: &Pending) -> Result<decode::Outcome, Cancelled> {
        Ok(self.wait(&pending.rx, false)?.unwrap_or_else(|| Err("识别线程已退出".into())))
    }
}

// Only an unambiguous silence may commit without a transcript. Keep the original
// samples available for a second pass when the conditioned signal was rejected.
fn decode_piece(
    raw: &[f32],
    mut decode: impl FnMut(&[f32]) -> Result<(String, u64), String>,
) -> Result<Option<Piece>, String> {
    if raw.is_empty() {
        return Ok(None);
    }
    let prepared = audio::prepare_for_asr(raw);
    if prepared.is_none() && !audio::possible_speech(raw) {
        return Ok(None);
    }
    let start = Instant::now();
    if let Some(prep) = prepared {
        if let Ok((text, ms)) = decode(&prep.pcm) {
            if !text.trim().is_empty() {
                return Ok(Some(Piece { text, ms, gain_db: prep.gain_db }));
            }
        }
    }
    let (text, _) = decode(raw)?;
    if text.trim().is_empty() {
        if !audio::possible_speech(raw) {
            return Ok(None);
        }
        return Err("有声音但未能识别".into());
    }
    Ok(Some(Piece { text, ms: start.elapsed().as_millis() as u64, gain_db: 0.0 }))
}

/// 两种模式都用 Clean：41 条个人长短集实测，Cohere 2.0 Clean 相对 Verbatim 在长段 8 胜 22 平 0 负、覆盖率与相似度双升且略快。
const ASR_STYLE: Style = Style::Clean;

/// 把文字按 UI 自动化焦点状态交付到 `target`，返回交付方式标签和焦点描述。
fn deliver_final(
    app: &AppHandle,
    uia: Option<&win::Uia>,
    target: isize,
    text: &str,
    extra_toast: &str,
    allow_learn: bool,
    pinned: Option<&[i32]>,
    from_ball: bool,
) -> (&'static str, String) {
    let now_fg = win::foreground();
    let same_target = || (target == 0 || win::foreground() == target)
        && pinned.is_none_or(|field| uia.and_then(win::Uia::field_id).as_deref() == Some(field));
    if !same_target() {
        show(app, now_fg, Capsule {
            state: CapsuleState::Card, text: text.to_owned(), note: "焦点已变，未写入".into(),
        });
        return ("card:switched", "switched".into());
    }

    let eff_target = if target != 0 { target } else { now_fg };
    let (focus, focus_desc) = uia
        .map(|u| u.probe(eff_target))
        .unwrap_or((Focus::Unknown, "no-uia".into()));
    trace!("焦点探测：{focus:?} ({focus_desc})");

    if from_ball && focus != Focus::Editable && focus != Focus::Password {
        show(app, eff_target, Capsule {
            state: CapsuleState::Card, text: text.to_owned(), note: "未确认输入框".into(),
        });
        return ("card:no-field", focus_desc);
    }
    match focus {
        Focus::Password => {
            show_toast(app, eff_target, "密码框不自动写入", Duration::from_millis(2500));
            ("blocked:password", focus_desc)
        }
        Focus::NotEditable => {
            let _ = copy_to_clipboard(text);
            show_toast(
                app,
                eff_target,
                "没有输入框，已复制 · Ctrl+V 粘贴",
                Duration::from_millis(2600),
            );
            ("clipboard:not-editable", focus_desc)
        }
        Focus::Editable | Focus::Unknown => {
            if !win::wait_modifiers_released() || !same_target() {
                show(app, eff_target, Capsule {
                    state: CapsuleState::Card, text: text.to_string(), note: "未写入，可复制".into(),
                });
                return ("card:not-ready", focus_desc);
            }

            let restore = focus == Focus::Editable;
            let field = if allow_learn && eff_target != 0 && config::learning_enabled() {
                let id = uia.and_then(win::Uia::field_id);
                if id.is_none() {
                    learn::log_line(app, &format!("拿不到输入框标识，这次不学词 app={}", win::exe_name(eff_target)));
                }
                id
            } else { None };
            match paste_text_fast(text, restore, same_target) {
                Ok(()) => {
                    if !extra_toast.is_empty() {
                        show_toast(app, eff_target, extra_toast, Duration::from_millis(2500));
                    } else {
                        hide(app);
                    }
                    if let Some(field) = field {
                        let app_cb = app.clone();
                        let t_cb = eff_target;
                        learn::start_watch(app.clone(), eff_target, field, text.to_string(), move |note| {
                            send_ev(&app_cb, Ev::Learned(t_cb, note));
                        });
                    }
                    if restore {
                        ("paste:editable", focus_desc)
                    } else {
                        ("paste:unknown", focus_desc)
                    }
                }
                Err(why) => {
                    show(app, eff_target, Capsule {
                        state: CapsuleState::Card, text: text.to_string(), note: why.into(),
                    });
                    ("card:clipboard-err", focus_desc)
                }
            }
        }
    }
}

fn controller(app: AppHandle, rx: mpsc::Receiver<Ev>) {
    let rec = audio::Recorder::new();
    let decoder = Decoder::start();
    let uia = win::Uia::new();
    let mut recording: Option<Recording> = None;

    let start_recording = |rec: &audio::Recorder, app: &AppHandle, pressed: Instant, offer: Option<Offer>, from_ball: bool| -> Option<Recording> {
        win::swallow_alt_menu_if_held();
        learn::finish_watch();
        if let Some(o) = &offer { win::return_overlay_focus(o.window); }
        let near = win::foreground();
        let cfg = config::get();
        let field = offer.as_ref().and_then(|o| o.field.clone());
        if offer.as_ref().is_some_and(|o| o.window != near)
            || field.as_ref().is_some_and(|id| uia.as_ref().and_then(win::Uia::field_id).as_ref() != Some(id)) {
            let g = show(app, near, Capsule { state: CapsuleState::Error, text: "输入框已变化".into(), note: "no-copy".into() });
            hide_later(app, g, Duration::from_secs(2));
            return None;
        }
        match rec.start(&cfg) {
            Ok(mic_name) => {
                let opened = Instant::now();
                let started = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_millis() as i64;
                let busy = win::Busy::hold();
                if uia.as_ref().is_some_and(|u| u.probe(near).0 == Focus::Password) {
                    let _ = rec.stop_raw();
                    drop(busy);
                    show_toast(app, near, "密码框不录入", Duration::from_secs(2));
                    return None;
                }
                let screen = if cfg.mode == Mode::Deep { context::capture(near) } else { Default::default() };
                show_overlay(
                    app,
                    near,
                    Capsule { state: CapsuleState::Listening, ..Default::default() },
                );
                Some(Recording {
                    busy, started, raw_parts: Vec::new(),
                    target: near, field, from_ball,
                    screen,
                    id: NEXT_SESSION.fetch_add(1, Ordering::Relaxed),
                    diag: cfg.keep_history && diag_dir(app).is_some(),
                    cfg,
                    defer_tail: false,
                    t0: opened,
                    mic_open_ms: opened.duration_since(pressed).as_millis(),
                    fresh: true,
                    seg_start: 0,
                    pending: None,
                    next_cut: opened + Duration::from_secs(audio::SEGMENT_SECONDS as u64),
                    committed_aliased: Vec::new(),
                    committed_hits: Vec::new(),
                    mic_name,
                    focus_app: win::exe_name(near),
                    max_gain_db: 0.0,
                    diag_rate: 0,
                    diag_segs: Vec::new(),
                    lead: 0,
                    last_raw: String::new(),
                })
            }
            Err(e) => {
                let g = show(
                    app,
                    near,
                    Capsule {
                        state: CapsuleState::Error,
                        text: e,
                        note: "no-copy".into()
                    },
                );
                hide_later(app, g, Duration::from_secs(3));
                None
            }
        }
    };

    let cancel_recording = |rec: &audio::Recorder, app: &AppHandle, recording: &mut Option<Recording>| {
        if let Some(st) = recording.take() {
            st.screen.stop();
            win::block_typeless_paste(30_000 + st.t0.elapsed().as_millis() as u64 / 10);
            log_keys(app, "取消");
            let _ = rec.stop_raw();
            hide(app);
        }
    };

    let finish_recording = |mut st: Recording,
                            released: Instant,
                            rec: &audio::Recorder,
                            rx: &mpsc::Receiver<Ev>,
                            app: &AppHandle,
                            uia: Option<&win::Uia>| {
        win::swallow_alt_menu_if_held();
        st.screen.stop();
        // Typeless 在后台跟录：它的结果晚几秒才到，拦下它那次粘贴（长录音它更慢，多给些时间）。
        win::block_typeless_paste(30_000 + st.t0.elapsed().as_millis() as u64 / 10);
        log_keys(app, "结束");
        let cfg = st.cfg.clone();
        let held = released.saturating_duration_since(st.t0);
        let target = st.target;
        win::return_overlay_focus(target);

        let no_segments = st.committed_aliased.is_empty();
        let test_wav = cfg!(debug_assertions) && std::env::var_os("VALLEY_TEST_WAV").is_some();

        // 按住模式误触秒松：不等尾音，立即关闭。
        if !test_wav && no_segments && cfg.trigger == Trigger::Hold && held < MIN_HOLD {
            let _ = rec.stop_raw();
            hide(app);
            return;
        }

        // 先切处理态给用户即时反馈，同时多留 70ms 尾音防止最后一个字被截断。
        let note = if decoder.ready() {
            ""
        } else {
            "识别模型装载中"
        };
        show(
            app,
            target,
            Capsule {
                state: CapsuleState::Working,
                note: note.into(),
                ..Default::default()
            },
        );
        let mut control = Finishing { events: rx, esc_raw: cfg.esc_raw, raw: false };
        if !test_wav && control.capture_tail(Duration::from_millis(TAIL_CAPTURE_MS)).is_err() {
            let _ = rec.stop_raw();
            hide(app);
            return;
        }

        // 在等待分段结果之前关闭麦克风并固定尾音边界，不把推理耗时录进下一段。
        let (all_raw, rate, base, mut prefix) = rec.stop_buffer();
        let capture_ms = released.elapsed().as_millis();
        let abort = || hide(app);
        let t_pending = Instant::now();
        if let Some(pending) = st.pending.take() {
            match control.decode(&pending) {
                Ok(result) => st.commit_segment(result, pending.consumed),
                Err(_) => return abort(),
            }
        }
        let segment_wait_ms = t_pending.elapsed().as_millis();
        let no_segments = st.committed_aliased.is_empty();

        // 尾段同样带上前一段末尾，识别后去掉重复（见 text::drop_overlap）。
        let committed_at = st.seg_start.saturating_sub(base).min(all_raw.len());
        let tail_lead = if st.seg_start > 0 && !no_segments { audio::overlap_samples(rate).min(committed_at) } else { 0 };
        let remaining = &all_raw[committed_at - tail_lead..];
        let mut test_override = false;
        let tail_16k = if test_wav {
            if let Ok(b) = std::fs::read(std::env::temp_dir().join("valley-test-input.wav")) {
                test_override = true;
                b.get(44..)
                    .unwrap_or_default()
                    .chunks_exact(2)
                    .map(|c| i16::from_le_bytes([c[0], c[1]]) as f32 / 32768.0)
                    .collect::<Vec<f32>>()
            } else {
                audio::resample(remaining, rate)
            }
        } else {
            audio::resample(remaining, rate)
        };

        let total_audio_s = if test_override {
            tail_16k.len() as f64 / 16000.0
        } else {
            (base + all_raw.len()) as f64 / rate.max(1) as f64
        };
        if cfg!(debug_assertions) {
            let full_16k = if test_override {
                tail_16k.clone()
            } else {
                audio::resample(&all_raw, rate)
            };
            dump_wav(&full_16k);
        }
        let mut saved_audio = if !test_override && st.diag {
            Some((all_raw, rate))
        } else {
            drop(all_raw);
            None
        };

        if !test_override && no_segments && st.seg_start == 0 && tail_16k.len() < 4800 {
            hide(app);
            return;
        }
        let stop_ms = released.elapsed().as_millis();

        let style = ASR_STYLE;
        let mut asr_ms = 0u64;
        let mut tail_aliased = String::new();
        let mut tail_hits: Vec<String> = Vec::new();

        let request = [st.id, st.seg_start as u64];
        let tail = if tail_16k.is_empty() {
            Ok(None)
        } else {
            let pending = decoder.submit(tail_16k, 16000, style, request);
            match control.decode(&pending) {
                Ok(result) => result,
                Err(_) => return abort(),
            }
        };
        let mut failure = None;
        match tail {
            Ok(Some(piece)) => {
                asr_ms = piece.ms;
                st.max_gain_db = st.max_gain_db.max(piece.gain_db);
                let seg = dict::with(|d| pipeline::segment(d, &st.last_raw, &piece.text, tail_lead > 0 && !test_override));
                // 历史里的识别原文和前面各段一样记去掉重叠后的（以前尾段带着和上一段重复的约 1.2 秒）。
                if cfg.keep_history { st.raw_parts.push(seg.raw.clone()); }
                (tail_aliased, tail_hits) = (seg.aliased, seg.hits);
                if st.diag || cfg.keep_history {
                    let r = rate.max(1) as f64;
                    st.diag_segs.push(serde_json::json!({
                        "kind": "tail",
                        "start_s": ((st.seg_start as f64 / r) * 100.0).round() / 100.0,
                        "end_s": (total_audio_s * 100.0).round() / 100.0,
                        "asr_ms": piece.ms,
                        "gain_db": (piece.gain_db * 10.0).round() / 10.0,
                        "raw_asr": piece.text,
                        "aliased": tail_aliased,
                    }));
                }
            }
            Ok(None) => {}
            Err(error) => failure = Some(error),
        }

        if let Some(error) = failure {
            let partial = text::join_parts(&st.committed_aliased);
            let message = if partial.is_empty() {
                Capsule { state: CapsuleState::Error, text: format!("识别失败：{error}"), note: "no-copy".into() }
            } else {
                *app.state::<Arc<Shared>>().last.lock().unwrap() = partial.clone();
                Capsule { state: CapsuleState::Card, text: partial, note: "末段识别失败，以下仅为已识别部分".into() }
            };
            let g = show(app, target, message);
            hide_later(app, g, Duration::from_secs(12));
            return;
        }
        let mut all_aliased_parts = st.committed_aliased;
        if !tail_aliased.trim().is_empty() {
            all_aliased_parts.push(tail_aliased.clone());
        }
        let joined_aliased = text::join_parts(&all_aliased_parts);
        if joined_aliased.trim().is_empty() {
            let g = show(
                app,
                target,
                Capsule {
                    state: CapsuleState::Error,
                    text: "没有听到说话".into(),
                    ..Default::default()
                },
            );
            hide_later(app, g, Duration::from_millis(1500));
            return;
        }

        // 整理（mode = "deep"）：整段加音近候选词和屏幕文字一次发给云端。没配 API 或请求失败时退回原话并提示。
        let t_polish = Instant::now();
        let mut final_text = joined_aliased.clone();
        let mut extra_toast = String::new();
        let mut guard_reasons: Vec<String> = Vec::new();
        let mut deep_usage: Option<polish::ApiUsage> = None;
        let mut diag_polish: Vec<polish::ChunkTrace> = Vec::new();
        let mut all_terms_hit: Vec<String> = st.committed_hits.clone();
        for term in &tail_hits {
            if !all_terms_hit.contains(term) {
                all_terms_hit.push(term.clone());
            }
        }
        let mut all_terms_candidates: Vec<String> = Vec::new();
        let all_screen_terms: Vec<String> = Vec::new();

        if !control.raw && cfg.mode == Mode::Deep {
            show(
                app,
                target,
                Capsule {
                    state: CapsuleState::Working,
                    note: "整理中".into(),
                    ..Default::default()
                },
            );
            let (ptx, prx) = mpsc::bounded(1);
            let src_clone = joined_aliased.clone();
            let mut hits = st.committed_hits;
            for term in tail_hits {
                if !hits.contains(&term) { hits.push(term); }
            }
            let cfg_clone = cfg.clone();
            // 屏幕文字一起发给 DeepSeek 纠错（2026-12-15 A/B 差别很大）。短句松键时后台可能还没读完，最多再等 400 ms。
            let until = Instant::now() + Duration::from_millis(400);
            while st.screen.get().is_none() && Instant::now() < until {
                std::thread::sleep(Duration::from_millis(20));
            }
            // 屏幕长了按和这次口述的相关度挑行（valley_text::screen::pick_lines），仍然最多 DEEP_SCREEN_MAX 字。
            let screen_text = st.screen.get().map(|_| st.screen.deep_for(&src_clone)).unwrap_or_default();
            std::thread::Builder::new()
                .name("polish-deep".into())
                .spawn(move || {
                    let api = cfg_clone.deep_api();
                    let candidates = if api.ready() { dict::with(|d| pipeline::terms(d, &src_clone)) } else { Vec::new() };
                    let _ = ptx.send(pipeline::deep(&api, &src_clone, &hits, &candidates, &screen_text));
                })
                .ok();

            match control.wait(&prx, true) {
                Ok(Some((out, usage))) => {
                    deep_usage = usage;
                    final_text = out.text.clone();
                    guard_reasons = out.guard_reasons;
                    for t in &out.terms_candidates {
                        if !all_terms_candidates.contains(t) { all_terms_candidates.push(t.clone()); }
                    }
                    if st.diag || cfg.keep_history {
                        diag_polish.extend(out.chunks);
                    }
                    if out.used_fallback && !out.note.is_empty() {
                        extra_toast = out.note;
                    }
                }
                Ok(None) if control.raw => extra_toast = "已用识别原文".into(),
                Ok(None) => {}
                Err(_) => return abort(),
            }
        }
        let polish_ms = t_polish.elapsed().as_millis();

        for event in rx.try_iter() {
            if control.handle(event).is_err() { return abort(); }
        }
        if control.raw && final_text != joined_aliased {
            final_text = joined_aliased.clone();
            extra_toast = "已用识别原文".into();
            guard_reasons.clear();
        }
        let t_deliver = Instant::now();
        let (how, focus_desc) =
            deliver_final(app, uia, target, &final_text, &extra_toast, cfg.learn, st.field.as_deref(), st.from_ball);
        // 交付完就算处理完，后面写历史和日志时热键、悬浮球已经可以用。
        drop(st.busy);
        if how == "blocked:password" { return; }
        *app.state::<Arc<Shared>>().last.lock().unwrap() = final_text.clone();

        // 诊断原音的重采样和写盘放到后台，历史记录先出现（最长 180 秒的音频要几十到上百毫秒）。
        let diag_job = (st.diag && config::get().keep_history).then(|| diag_dir(app)).flatten().map(|dir| {
            let audio = saved_audio.take().filter(|_| total_audio_s <= 180.0);
            let report = serde_json::json!({
                "session": st.id,
                "app_rev": env!("VALLEY_GIT_REV"),
                "mode": cfg.mode,
                "mic": st.mic_name,
                "focus_app": st.focus_app,
                "rate": rate,
                "audio_s": (total_audio_s * 100.0).round() / 100.0,
                "early_reused": false,
                "segments": st.diag_segs,
                "joined_aliased": joined_aliased,
                "terms_hit": all_terms_hit,
                "terms_candidates": all_terms_candidates,
                "screen_terms": all_screen_terms,
                "polish_chunks": diag_polish,
                "final_text": final_text,
                "guard": guard_reasons,
            });
            (dir, audio, std::mem::take(&mut prefix), report)
        });

        if !test_override && cfg.keep_history && config::get().keep_history {
            let prompt_ver = if cfg.mode == Mode::Deep { polish::DEEP_PROMPT_VER } else { "faithful-v1" };
            let meta = serde_json::json!({
                "app_rev": env!("VALLEY_GIT_REV"),
                "app_built": env!("VALLEY_BUILD_UNIX"),
                "prompt_ver": prompt_ver,
                "mode": cfg.mode,
                "mic": st.mic_name,
                "focus_app": st.focus_app,
                "audio_s": (total_audio_s * 100.0).round() / 100.0,
                "asr_ms": asr_ms,
                "polish_ms": polish_ms,
                "total_ms": released.elapsed().as_millis(),
                "gain_db": (st.max_gain_db * 10.0).round() / 10.0,
                "early_reused": false,
                "esc_raw": control.raw,
                "segments": st.diag_segs,
                "terms_hit": all_terms_hit,
                "terms_candidates": all_terms_candidates,
                "screen_terms": all_screen_terms,
                "screen_chars": st.screen.get().map(|s| s.chars),
                "screen_ms": st.screen.get().map(|s| s.ms),
                "screen_reads": st.screen.get().map(|s| s.reads),
                "polish_chunks": diag_polish,
                "guard_reasons": guard_reasons,
                "deep_usage": deep_usage,
            });
            history::save(app.clone(), history::Dictation {
                started: st.started,
                ms: (total_audio_s * 1000.0).round() as i64,
                mode: cfg.mode.as_str().into(),
                raw: st.raw_parts.join(""),
                draft: joined_aliased,
                text: final_text.clone(),
                meta_json: meta.to_string(),
            });
        }
        if let Some((dir, audio, mut prefix, report)) = diag_job {
            let _ = std::thread::Builder::new().name("diag-write".into()).spawn(move || {
                let _ = std::fs::create_dir_all(&dir);
                if let Some((raw, r)) = audio {
                    prefix.extend(audio::resample(&raw, r));
                    write_wav(&dir.join("diag-last.wav"), &prefix);
                }
                if let Ok(bytes) = serde_json::to_vec_pretty(&report) {
                    let _ = std::fs::write(dir.join("diag-last.json"), bytes);
                }
            });
        }
        log_latency(
            app,
            serde_json::json!({
                "session": st.id,
                "segments": all_aliased_parts.len(),
                "screen_terms": st.screen.get().map(|s| s.terms.len()),
                "recovered_tail": st.defer_tail,
                "audio_s": (total_audio_s * 100.0).round() / 100.0,
                "mic_open_ms": st.mic_open_ms,
                "early_reused": false,
                "capture_ms": capture_ms,
                "segment_wait_ms": segment_wait_ms,
                "stop_ms": stop_ms,
                "asr_ms": asr_ms,
                "polish_ms": polish_ms,
                "deliver_ms": t_deliver.elapsed().as_millis(),
                "total_ms": released.elapsed().as_millis(),
                "chars": final_text.chars().count(),
                "gain_db": (st.max_gain_db * 10.0).round() / 10.0,
                "mode": cfg.mode,
                "mic": st.mic_name,
                "focus": focus_desc,
                "how": how,
                "guard": guard_reasons,
            }),
        );
    };

    // 非录音态永久等待事件，录音时才驱动 40ms 波形和 200ms 分段检查。
    let mut next_level = Instant::now();
    let mut ball: Option<Offer> = None;
    let mut pending_orb: Option<(isize, Instant)> = None;
    loop {
        let incoming = if let Some(st) = &mut recording {
            if let Some(pending) = st.pending.as_ref() {
                // 一拿到分段结果便开始整理，不等下一次电平刷新。
                mpsc::select_biased! {
                    recv(rx) -> event => event.map_err(|_| RecvTimeoutError::Disconnected),
                    recv(pending.rx) -> out => {
                        let consumed = pending.consumed;
                        st.pending = None;
                        st.commit_segment(out.unwrap_or_else(|_| Err("识别线程已退出".into())), consumed);
                        continue;
                    },
                    default(next_level.saturating_duration_since(Instant::now())) => Err(RecvTimeoutError::Timeout),
                }
            } else {
                rx.recv_deadline(next_level)
            }
        } else if let Some((_, due)) = pending_orb {
            rx.recv_deadline(due)
        } else {
            rx.recv().map_err(|_| RecvTimeoutError::Disconnected)
        };
        match incoming {
            Ok(ev) => match ev {
                Ev::Hide(g) => {
                    if g == app.state::<Arc<Shared>>().generation.load(Ordering::Acquire) { hide(&app); }
                }
                Ev::Learned(window, note) => {
                    // 用户可能改完就切走了，提示跟着当前前台窗口出现；正在录音或有面板时不打扰。
                    if recording.is_none() && win::ORB.load(Ordering::Acquire) == 0
                        && app.state::<Arc<Shared>>().panel.load(Ordering::Acquire) == 0 {
                        let near = if window == win::foreground() { window } else { win::foreground() };
                        show_learned_toast(&app, near, note);
                    }
                }
                Ev::BallStart(at, id) => {
                    if recording.is_some() || win::BUSY.load(Ordering::SeqCst) { continue; }
                    if ball.as_ref().is_none_or(|b| b.id != id) { continue; }
                    let offer = ball.take().unwrap();
                    if id != app.state::<Arc<Shared>>().generation.load(Ordering::SeqCst) { continue; }
                    if !config::get().shake_ball { hide(&app); continue; }
                    pending_orb = None;
                    recording = start_recording(&rec, &app, at, Some(offer), true);
                    if let Some(st) = &mut recording {
                        st.cfg.trigger = Trigger::Toggle;
                        st.fresh = false;
                    }
                }
                Ev::BallDismiss(id) => {
                    if let Some(Offer { id: generation, .. }) = ball {
                        if id != 0 && id != generation { continue; }
                        ball = None;
                        if generation == app.state::<Arc<Shared>>().generation.load(Ordering::SeqCst) {
                            hide(&app);
                        }
                    }
                }
                Ev::CapsuleCancel => {
                    if recording.is_some() {
                        cancel_recording(&rec, &app, &mut recording);
                    } else {
                        hide(&app);
                    }
                }
                Ev::CapsuleDone(at) => {
                    if let Some(st) = recording.take() {
                        finish_recording(st, at, &rec, &rx, &app, uia.as_ref());
                    }
                }
                Ev::Key(k, at) => {
                    trace!("按键 {k:?}");
                    let hold = recording.as_ref().map(|st| st.cfg.trigger == Trigger::Hold)
                        .unwrap_or_else(|| config::get().trigger == Trigger::Hold);
                    match k {
                        Key::Shake => {
                            if recording.is_some() || win::BUSY.load(Ordering::SeqCst)
                                || win::ORB.load(Ordering::Acquire) != 0 || at.elapsed() > Duration::from_millis(400) { continue; }
                            let target = win::foreground();
                            if config::get().shake_ball && app.state::<Arc<Shared>>().panel.load(Ordering::Acquire) == 0 {
                                pending_orb = Some((target, at + BALL_DELAY));
                            }
                        }
                        Key::TalkDown => {
                            pending_orb = None;
                            ball = None;
                            if recording.is_none() { win::ORB.store(0, Ordering::Release); }
                            if hold {
                                if recording.is_none() {
                                    recording = start_recording(&rec, &app, at, None, false);
                                }
                            } else if let Some(st) = recording.take() {
                                finish_recording(st, at, &rec, &rx, &app, uia.as_ref());
                            } else {
                                recording = start_recording(&rec, &app, at, None, false);
                            }
                        }
                        Key::TalkUp => {
                            if hold {
                                if let Some(st) = recording.take() {
                                    finish_recording(st, at, &rec, &rx, &app, uia.as_ref());
                                }
                            } else if let Some(ref mut st) = recording {
                                st.fresh = false;
                            }
                        }
                        Key::TalkAbort => {
                            if hold {
                                cancel_recording(&rec, &app, &mut recording);
                            } else if recording.as_ref().is_some_and(|st| st.fresh) {
                                cancel_recording(&rec, &app, &mut recording);
                            }
                        }
                        Key::Esc => {
                            if recording.is_some() {
                                cancel_recording(&rec, &app, &mut recording);
                            }
                        }
                        Key::PasteLast => {
                            if recording.is_some() {
                                continue;
                            }
                            let last = app.state::<Arc<Shared>>().last.lock().unwrap().clone();
                            if last.is_empty() {
                                show_toast(&app, win::foreground(), "还没有上一条听写记录", Duration::from_millis(1800));
                                continue;
                            }
                            win::swallow_alt_menu_if_held();
                            let target = win::foreground();
                            let _ = deliver_final(&app, uia.as_ref(), target, &last, "", false, None, false);
                        }
                    }
                }
            },
            Err(RecvTimeoutError::Timeout) => {
                if let Some(st) = &mut recording {
                    next_level = Instant::now() + Duration::from_millis(40);
                    let _ = app.emit_to("capsule", "level", audio::level());
                    st.tick(&rec, &decoder);
                } else if let Some((target, _)) = pending_orb.take() {
                    if target != win::foreground() || !config::get().shake_ball || win::ORB.load(Ordering::Acquire) != 0 { continue; }
                    let field = uia.as_ref().and_then(|u| {
                        let el = u.focused()?;
                        (u.probe(target).0 == Focus::Editable).then(|| win::field_id(&el)).flatten()
                    });
                    if target != win::foreground() || !rx.is_empty() { continue; }
                    let id = show(&app, target, Capsule { state: CapsuleState::Ball, ..Default::default() });
                    ball = Some(Offer { id, window: target, field });
                }
            }
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }
}

fn send_ev(app: &AppHandle, ev: Ev) {
    let _ = app.state::<Arc<Shared>>().ev_tx.send(ev);
}

// ------------------------------------------------------------------ Tauri 命令

#[tauri::command]
fn get_config() -> config::Config {
    config::get()
}

#[tauri::command]
async fn set_config(app: AppHandle, patch: serde_json::Value) -> Result<config::Config, String> {
    tauri::async_runtime::spawn_blocking(move || {
        // 写盘、启动或等待模型退出都不占用窗口线程。设置窗口重建时也要串行提交。
        static WRITER: Mutex<()> = Mutex::new(());
        let _writer = WRITER.lock().unwrap();
        let previous = config::get();
        let cfg = config::patch(patch)?;
        if cfg.shake_ball != previous.shake_ball {
            win::set_mouse(cfg.shake_ball);
            send_ev(&app, Ev::BallDismiss(0));
        }
        if cfg.autostart != previous.autostart { win::set_autostart(cfg.autostart); }
        if previous.learn && !cfg.learn { learn::cancel_watch(); }
        if cfg.talk_keys != previous.talk_keys || cfg.paste_keys != previous.paste_keys || cfg.keep_history != previous.keep_history {
            win::set_bindings(&cfg.talk_keys, &cfg.paste_keys, shadow_typeless(&cfg));
        }
        if cfg.talk_keys != previous.talk_keys || cfg.trigger != previous.trigger {
            update_tray_tooltip(&app, &cfg);
        }
        Ok(cfg)
    }).await.map_err(|e| e.to_string())?
}

#[tauri::command]
async fn capture_hotkey() -> Vec<u32> {
    tauri::async_runtime::spawn_blocking(|| win::capture(Duration::from_secs(10)))
        .await
        .unwrap_or_default()
}

#[tauri::command]
fn cancel_capture() {
    win::cancel_capture();
}

#[tauri::command]
async fn test_polish_api(base: String, key: String, model: String) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || polish::test_api(&base, &key, &model))
        .await
        .map_err(|e| format!("测试任务异常：{e}"))?
}

#[tauri::command]
fn preview_dictionary(text: String) -> Vec<dict::PreviewPart> {
    dict::preview(&text)
}

#[tauri::command]
fn get_decisions() -> Result<Option<dict::Decisions>, String> {
    dict::get_decisions()
}

#[tauri::command]
async fn set_dictionary(entries: Vec<dict::AliasEntry>, decisions: dict::Decisions) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || dict::set_dictionary(entries, decisions))
        .await.map_err(|e| e.to_string())?
}

#[tauri::command]
fn get_learned() -> dict::LearnedStore {
    dict::get_learned()
}

#[tauri::command]
fn accept_suggestion(app: AppHandle, wrong: String, right: String) -> Result<dict::LearnedStore, String> {
    let store = dict::accept_suggestion(&wrong, &right)?;
    let _ = app.emit("learned-updated", store.clone());
    Ok(store)
}

#[tauri::command]
fn dismiss_suggestion(app: AppHandle, wrong: String, right: String) -> Result<dict::LearnedStore, String> {
    let store = dict::dismiss_suggestion(&wrong, &right)?;
    let _ = app.emit("learned-updated", store.clone());
    Ok(store)
}

#[tauri::command]
fn remove_learned(app: AppHandle, canonical: String) -> Result<dict::LearnedStore, String> {
    let store = dict::remove_learned(&canonical)?;
    let _ = app.emit("learned-updated", store.clone());
    Ok(store)
}

#[tauri::command]
fn capsule_copy(app: AppHandle, id: u64) {
    if id != app.state::<Arc<Shared>>().generation.load(Ordering::Acquire) { return; }
    let text = app.state::<Arc<Shared>>().last.lock().unwrap().clone();
    if copy_to_clipboard(&text) { send_ev(&app, Ev::Hide(id)); }
}

#[tauri::command]
fn capsule_close(app: AppHandle, id: u64) {
    send_ev(&app, Ev::Hide(id));
}

#[tauri::command]
fn capsule_cancel(app: AppHandle) {
    send_ev(&app, Ev::CapsuleCancel);
}

#[tauri::command]
fn ball_start(app: AppHandle, id: u64) {
    send_ev(&app, Ev::BallStart(Instant::now(), id));
}

#[tauri::command]
fn ball_dismiss(app: AppHandle, id: u64) {
    send_ev(&app, Ev::BallDismiss(id));
}

#[tauri::command]
fn panel_resize(window: tauri::WebviewWindow, id: u64, expanded: bool) {
    if window.label() != "capsule" || id == 0 || window.state::<Arc<Shared>>().panel.load(Ordering::Acquire) != id { return; }
    if let Ok(hwnd) = window.hwnd() {
        let (w,h) = panel_size(expanded);
        win::show_capsule(hwnd.0 as isize, 0, w, h, window.scale_factor().unwrap_or(1.), win::Placement::Resize);
    }
}

#[tauri::command]
fn overlay_move(window: tauri::WebviewWindow, id: u64, dx: f64, dy: f64, expanded: bool) {
    if window.label() != "capsule" || id == 0 { return; }
    let state = window.state::<Arc<Shared>>();
    let (w, h) = if state.panel.load(Ordering::Acquire) == id {
        panel_size(expanded)
    } else if state.capsule_drag.load(Ordering::Acquire) == id {
        CAPSULE_SIZE
    } else if win::ORB.load(Ordering::Acquire) == id {
        BALL_SIZE
    } else { return; };
    if !dx.is_finite() || !dy.is_finite() || dx.abs() > w/2. || dy.abs() > h/2. { return; }
    if let Ok(hwnd) = window.hwnd() {
        win::show_capsule(hwnd.0 as isize, 0, w, h, window.scale_factor().unwrap_or(1.), win::Placement::Drag(dx, dy));
    }
}

#[tauri::command]
fn capsule_done(app: AppHandle) {
    send_ev(&app, Ev::CapsuleDone(Instant::now()));
}

fn open_settings(app: &AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.show();
        let _ = w.unminimize();
        let _ = w.set_focus();
        return;
    }
    let Some(cfg) = app.config().app.windows.iter().find(|w| w.label == "main").cloned() else {
        return;
    };
    match tauri::WebviewWindowBuilder::from_config(app, &cfg).and_then(|b| b.build()) {
        Ok(w) => {
            let _ = w.set_focus();
        }
        Err(e) => eprintln!("设置窗口打不开：{e}"),
    }
}

pub fn run() {
    let app = tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _, _| open_settings(app)))
        .invoke_handler(tauri::generate_handler![
            history::history_page,
            history::history_insights,
            history::history_agent_brief,
            history::history_audio,
            history::history_download,
            history::history_delete,
            history::history_sync,
            get_config,
            set_config,
            capture_hotkey,
            cancel_capture,
            test_polish_api,
            get_decisions,
            preview_dictionary,
            set_dictionary,
            get_learned,
            accept_suggestion,
            dismiss_suggestion,
            remove_learned,
            undo_learned,
            capsule_copy,
            capsule_close,
            capsule_cancel,
            capsule_done,
            ball_start,
            overlay_move,
            panel_resize,
            ball_dismiss,
        ])
        .setup(|app| {
            let handle = app.handle().clone();
            let data_dir = app
                .path()
                .app_data_dir()
                .unwrap_or_else(|_| std::env::temp_dir().join("local.valley.voice"));
            config::init(data_dir);
            dict::init();
            let cfg = config::get();
            history::start(handle.clone());
            win::set_bindings(&cfg.talk_keys, &cfg.paste_keys, shadow_typeless(&cfg));
            win::set_mouse(cfg.shake_ball);
            win::set_autostart(cfg.autostart);

            let (tx, rx) = mpsc::unbounded();
            let shared = Arc::new(Shared {
                last: Mutex::new(String::new()),
                generation: AtomicU64::new(0),
                panel: AtomicU64::new(0),
                capsule_drag: AtomicU64::new(0),
                ev_tx: tx.clone(),
            });
            app.manage(shared);

            if let Some(h) = capsule_hwnd(&handle) {
                win::make_capsule(h);
            }

            let open = MenuItem::with_id(app, "open", "打开设置", true, None::<&str>)?;
            let quit = MenuItem::with_id(app, "quit", "退出山谷", true, None::<&str>)?;
            let menu = Menu::with_items(app, &[&open, &quit])?;
            let action = if cfg.trigger == Trigger::Hold { "按住" } else { "按下" };
            TrayIconBuilder::with_id("valley")
                .icon(app.default_window_icon().cloned().expect("icon"))
                .tooltip(format!("山谷 Valley · {action} {} 说话", format_keys(&cfg.talk_keys)))
                .menu(&menu)
                .show_menu_on_left_click(false)
                .on_menu_event(|app, e| match e.id.as_ref() {
                    "open" => open_settings(app),
                    "quit" => app.exit(0),
                    _ => {}
                })
                .on_tray_icon_event(|tray, e| {
                    if let TrayIconEvent::Click {
                        button: MouseButton::Left,
                        button_state: MouseButtonState::Up,
                        ..
                    } = e
                    {
                        open_settings(tray.app_handle());
                    }
                })
                .build(app)?;

            let key_tx = tx.clone();
            win::start_hotkey(move |k| {
                let _ = key_tx.send(Ev::Key(k, Instant::now()));
            });
            let control_handle = handle.clone();
            std::thread::Builder::new()
                .name("controller".into())
                .spawn(move || controller(control_handle, rx))?;
            open_settings(&handle);
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("山谷启动失败");

    app.run(|_, event| {
        if let RunEvent::ExitRequested { code: None, api, .. } = event { api.prevent_exit(); }
    });
}

#[cfg(test)]
mod pipeline_tests {
    use super::*;

    #[test]
    fn keyboard_capsule_clears_the_toolbar() {
        assert_eq!(CAPSULE_SIZE, (240., 40.));
        // 按录像 3840×2160、250% 缩放估算，工具栏中心距底约 148 物理像素。
        assert!((CAPSULE_SIZE.1 + 2.) * 2.5 < 148. - 30.);
    }

    #[test]
    fn working_capsule_stays_where_it_is() {
        let working = Capsule { state: CapsuleState::Working, ..Default::default() };
        assert_eq!(placement(&working, 0, 8), (win::Placement::Stay, 0));
    }

    #[test]
    fn mouse_recording_keeps_the_same_window_until_delivery() {
        use win::Placement::*;
        let view = |state, note: &str| Capsule { state, note: note.into(), ..Default::default() };
        assert_eq!(placement(&view(CapsuleState::Ball, ""), 0, 7), (Center, 7));
        assert_eq!(placement(&view(CapsuleState::Ball, "改写"), 0, 8), (Center, 8));
        for state in [CapsuleState::Listening, CapsuleState::Working] {
            assert_eq!(placement(&view(state, "改写"), 7, 9), (Stay, 7));
            let expected = if state == CapsuleState::Listening { Bottom } else { Stay };
            assert_eq!(placement(&view(state, ""), 0, 9), (expected, 0));
        }
        assert_eq!(placement(&view(CapsuleState::Card, ""), 7, 10), (NearOverlay, 0));
    }

    #[test]
    fn cancel_has_priority_over_ready_results_and_esc_can_keep_only_asr() {
        let (tx, events) = mpsc::unbounded();
        let (model, reply) = mpsc::unbounded();
        let mut control = Finishing { events: &events, esc_raw: true, raw: false };
        model.send("识别").unwrap();
        tx.send(Ev::CapsuleCancel).unwrap();
        assert!(control.wait(&reply, false).is_err());
        tx.send(Ev::Key(Key::Esc, Instant::now())).unwrap();
        assert_eq!(control.wait(&reply, false).unwrap(), Some("识别"));
        model.send("润色").unwrap();
        assert_eq!(control.wait(&reply, true).unwrap(), None);
        assert_eq!(reply.try_recv().unwrap(), "润色");
        control.esc_raw = false;
        control.raw = false;
        tx.send(Ev::Key(Key::Esc, Instant::now())).unwrap();
        assert!(control.capture_tail(Duration::from_millis(70)).is_err());
        tx.send(Ev::CapsuleCancel).unwrap();
        assert!(control.wait(&reply, true).is_err());
        drop(model);
        assert!(control.wait(&reply, false).unwrap().is_none());
    }

    fn empty_recording() -> Recording {
        Recording {
            busy: win::Busy::hold(), started: 0, raw_parts: Vec::new(),
            target: 0, field: None, from_ball: false,
            screen: Default::default(),
            id: 1, cfg: config::Config::default(), t0: Instant::now(), fresh: false,
            seg_start: 0, next_cut: Instant::now(), pending: None, defer_tail: false,
            mic_open_ms: 0,
            committed_aliased: vec![], committed_hits: vec![],
            mic_name: String::new(), focus_app: String::new(), max_gain_db: 0.,
            diag: false, diag_rate: 0, diag_segs: vec![],
            lead: 0, last_raw: String::new(),
        }
    }

    #[test]
    fn overlapped_segment_advances_by_new_samples_and_drops_repeated_words() {
        let mut st = empty_recording();
        st.commit_segment(Ok(Some(Piece { text: "我们要用最快的思".into(), ms: 1, gain_db: 0. })), 30_000);
        assert_eq!(st.seg_start, 30_000);
        st.lead = 1_200;
        st.commit_segment(Ok(Some(Piece { text: "最快的思维，去说出来。".into(), ms: 1, gain_db: 0. })), 20_000);
        assert_eq!(st.seg_start, 48_800);
        assert_eq!(st.committed_aliased[1], "维，去说出来。");
        assert_eq!(st.lead, 0);
        // 失败时游标不动，重叠也不残留到下一次。
        st.lead = 1_200;
        st.commit_segment(Err("识别超时".into()), 20_000);
        assert_eq!((st.seg_start, st.lead), (48_800, 0));
    }

    #[test]
    fn live_segment_advances_only_after_success_or_clear_silence() {
        let mut st = empty_recording();
        st.commit_segment(Ok(Some(Piece { text: "第一句".into(), ms: 10, gain_db: 3. })), 1000);
        st.commit_segment(Ok(None), 300);
        assert_eq!(st.seg_start, 1300);
        st.commit_segment(Err("识别超时".into()), 800);
        assert!(st.defer_tail);
        assert_eq!(st.seg_start, 1300);
        assert_eq!(st.committed_aliased, ["第一句"]);
        assert_eq!(st.max_gain_db, 3.);
    }

    #[test]
    fn decoding_failures_retry_original_and_never_commit_missing_speech() {
        let pcm: Vec<f32> = (0..16000).map(|i| (i as f32 * 0.12).sin() * 0.03).collect();
        for first in [Ok((String::new(), 1)), Err("中断".to_string())] {
            let mut calls = 0;
            let recovered = decode_piece(&pcm, |samples| {
                calls += 1;
                if calls == 1 { return first.clone(); }
                assert_eq!(samples, pcm);
                Ok(("尾句".into(), 2))
            }).unwrap().unwrap();
            assert_eq!(recovered.text, "尾句");
            assert_eq!(calls, 2);
        }
        assert!(decode_piece(&pcm, |_| Err("超时".into())).is_err());
        assert!(decode_piece(&pcm, |_| Ok((" ".into(), 0))).is_err());
        assert!(decode_piece(&[0.0; 3200], |_| panic!("silence")).unwrap().is_none());
        assert_eq!(text::join_parts(&["使用 Claude".into(), "Code".into(), "检查".into()]), "使用 Claude Code检查");
    }

    fn wav_pcm16k(path: &str) -> Vec<f32> {
        let bytes = std::fs::read(path).unwrap_or_else(|e| panic!("{path}: {e}"));
        assert_eq!(&bytes[..4], b"RIFF");
        let mut at = 12;
        let mut fmt_ok = false;
        while at + 8 <= bytes.len() {
            let id = &bytes[at..at + 4];
            let len = u32::from_le_bytes(bytes[at + 4..at + 8].try_into().unwrap()) as usize;
            let body = &bytes[at + 8..(at + 8 + len).min(bytes.len())];
            if id == b"fmt " {
                // PCM、单声道、16 kHz、16 位
                fmt_ok = body[..4] == [1, 0, 1, 0] && body[4..8] == 16000u32.to_le_bytes() && body[14..16] == [16, 0];
            } else if id == b"data" {
                assert!(fmt_ok, "{path} 要 16 kHz 单声道 16 位 PCM");
                return body.chunks_exact(2).map(|s| i16::from_le_bytes([s[0], s[1]]) as f32 / 32768.).collect();
            }
            at += 8 + len + (len & 1);
        }
        panic!("{path} 没有 data 块");
    }

    /// 黄金回放：用生产的切段、识别重试、去重叠、规范化、词典替换和拼接逐条重放 WAV，
    /// 每条写一行 JSON：忠实模式成品 `faithful`，以及整理模式发给云端的 `<terms>`。
    /// VALLEY_GOLDEN_LIST 每行一个 WAV；VALLEY_GOLDEN_DICT 是词典快照目录；VALLEY_GOLDEN_OUT 是输出 JSONL；
    /// VALLEY_REPLAY_EXE 指向提供 `--engine` 的 valley.exe。
    #[test]
    #[ignore = "需要识别模型和显卡，由 eval/golden.py 调用"]
    fn golden_replay() {
        let Some(list) = std::env::var_os("VALLEY_GOLDEN_LIST") else { return };
        let out_path = std::env::var_os("VALLEY_GOLDEN_OUT").expect("VALLEY_GOLDEN_OUT");
        assert!(std::env::var_os("VALLEY_REPLAY_EXE").is_some(), "VALLEY_REPLAY_EXE");
        if let Some(dir) = std::env::var_os("VALLEY_GOLDEN_DICT") {
            config::init(dir.into());
        }
        dict::init();
        let mut engine = engine::Engine::spawn().unwrap();
        engine.wait_ready(Duration::from_secs(120)).unwrap();
        let mut lines = Vec::new();
        for wav in std::fs::read_to_string(list).unwrap().lines().map(str::trim).filter(|l| !l.is_empty()) {
            let pcm = wav_pcm16k(wav);
            let mut st = empty_recording();
            let style = ASR_STYLE;
            let mut cap = audio::ReplayCapture::new();
            let mut error = None;
            // 每段识别原文和「开头是否带着上一段末尾」，评测把它交给 `valley.exe --pipeline` 重放文字处理。
            let mut pieces: Vec<serde_json::Value> = Vec::new();
            let mut asr_ms = 0u64;
            for chunk in pcm.chunks(3200) {
                cap.push(chunk);
                if let audio::Cut::Audio { samples, lead, .. } = cap.take_segment(st.seg_start) {
                    st.lead = lead;
                    let request = [st.id, st.seg_start as u64];
                    let result = decode_piece(&samples, |p| engine.transcribe(p, style, request));
                    if let Ok(Some(p)) = &result {
                        pieces.push(serde_json::json!([p.text, lead > 0]));
                        asr_ms += p.ms;
                    }
                    st.commit_segment(result, samples.len());
                }
            }
            let (all_raw, base) = cap.stop();
            let no_segments = st.committed_aliased.is_empty();
            let committed_at = st.seg_start.saturating_sub(base).min(all_raw.len());
            let tail_lead = if st.seg_start > 0 && !no_segments { audio::overlap_samples(16000).min(committed_at) } else { 0 };
            let request = [st.id, st.seg_start as u64];
            let mut parts = st.committed_aliased.clone();
            let mut raw_parts = st.raw_parts.clone();
            match decode_piece(&all_raw[committed_at - tail_lead..], |p| engine.transcribe(p, style, request)) {
                Ok(Some(piece)) => {
                    pieces.push(serde_json::json!([piece.text, tail_lead > 0]));
                    asr_ms += piece.ms;
                    let seg = dict::with(|d| pipeline::segment(d, &st.last_raw, &piece.text, tail_lead > 0));
                    raw_parts.push(seg.raw);
                    let aliased = seg.aliased;
                    if !aliased.trim().is_empty() {
                        parts.push(aliased);
                    }
                }
                Ok(None) => {}
                Err(e) => error = Some(e),
            }
            let faithful = text::join_parts(&parts);
            let terms = dict::with(|d| pipeline::terms(d, &faithful));
            println!("{wav}: {} 段 {faithful}", parts.len());
            lines.push(serde_json::json!({
                "wav": wav,
                "segments": parts.len(),
                "defer_tail": st.defer_tail,
                "error": error,
                "raw": raw_parts.join(""),
                "faithful": faithful,
                "terms": terms,
                "pieces": pieces,
                "asr_ms": asr_ms,
            }).to_string());
        }
        drop(engine);
        std::fs::write(out_path, lines.join("\n") + "\n").unwrap();
    }
}
