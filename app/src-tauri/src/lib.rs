//! 山谷 Valley 常驻核心：
//! - 三层零掉线全局热键（WH_KEYBOARD_LL + Raw Input 监控兜底 + RegisterHotKey 内核兜底），任意界面（含无输入框、桌面、全屏、高权限窗口）随时一按即唤。
//! - 轻声语音 DSP 预处理（75Hz 高通 + 语音感知自适应响度归一化 + 软限幅 + 首尾静音缓冲 + 200ms 尾音保护）。
//! - 长口述按停顿切段（带 1.2 秒重叠）边录边识别；整理模式松键后整段发云端（DeepSeek）。
//! - 零阻塞极速上屏：剪贴板粘贴后立即隐藏胶囊并后台按序列号安全还原剪贴板（交付延迟 ~18ms）。

pub mod audio;
mod clipboard;
pub mod config;
mod models;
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
mod lan;
mod minutes;
mod phone;
#[cfg(windows)]
pub mod typeless;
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
use valley_text::cloud_asr::{self, CloudAsr};
use valley_text::rolling::{Ask, Rolling};
#[cfg(test)]
use valley_text::speech::decode_piece;
use valley_text::speech::{Decoded, Piece};

/// 按住模式下短于这个时长当误触，不识别；点按模式下短于这个时长收到重复说话键当抖动/回声忽略，避免秒停报「没有听到说话」。
const MIN_HOLD: Duration = Duration::from_millis(280);
/// 结束录音前多采 200ms 尾音，避免 WASAPI 缓冲截断最后一个字的辅音。
const TAIL_CAPTURE_MS: u64 = 200;

fn is_toggle_bounce(started: Instant, pressed: Instant) -> bool {
    pressed.saturating_duration_since(started) < MIN_HOLD
}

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
    Retry(u64),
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
    /// 发给主控线程的事件通道。
    ev_tx: mpsc::Sender<Ev>,
}

/// 胶囊窗口（键盘胶囊、悬浮球、结果卡片、提示）现在显示的是哪一次。每次显示或收起都换一个新代号，
/// 延时收起、复制、拖动、缩放都只认自己那一次，不会误关、误动后来的。只有 `show` 和 `hide` 改它。
pub(crate) struct Overlay {
    /// 最近一次显示或收起的代号。
    generation: AtomicU64,
    /// 正在显示的结果卡片的代号，0 = 没有。卡片开着时不自动收起，也不弹学词提示和悬浮球。
    panel: AtomicU64,
    /// 可拖动的键盘胶囊或结果条的代号，0 = 没有。录音、识别、整理一直沿用开始录音那次的。
    drag: AtomicU64,
    /// 悬浮球这次的代号，0 = 没有球。键盘钩子看到有球时不再检测摇鼠标。
    orb: AtomicU64,
}

pub(crate) static OVERLAY: Overlay = Overlay {
    generation: AtomicU64::new(0),
    panel: AtomicU64::new(0),
    drag: AtomicU64::new(0),
    orb: AtomicU64::new(0),
};

impl Overlay {
    fn generation(&self) -> u64 { self.generation.load(Ordering::SeqCst) }
    fn panel(&self) -> u64 { self.panel.load(Ordering::Acquire) }
    fn drag(&self) -> u64 { self.drag.load(Ordering::Acquire) }
    pub(crate) fn orb(&self) -> u64 { self.orb.load(Ordering::Acquire) }
    fn next(&self) -> u64 { self.generation.fetch_add(1, Ordering::SeqCst) + 1 }
    /// 有球或结果卡片时，学词提示和摇鼠标出球都不打扰。
    fn occupied(&self) -> bool { self.orb() != 0 || self.panel() != 0 }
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
/// 和 Typeless 共用说话键时两边各多留 38（32 的小球 + 6 的间距），胶囊照旧居中，小球在左边。
const CAPSULE_SIZE_TYPELESS: (f64, f64) = (316., 40.);
const BALL_SIZE: (f64, f64) = (60., 60.);
/// 摇鼠标后等一小会儿再出球，避免甩动途中就弹。
const BALL_DELAY: Duration = Duration::from_millis(100);

fn panel_size(expanded: bool) -> (f64, f64) {
    if expanded { (476., 256.) } else { (424., 84.) }
}

fn capsule_window_size_for(with_typeless: bool) -> (f64, f64) {
    if with_typeless { CAPSULE_SIZE_TYPELESS } else { CAPSULE_SIZE }
}

fn is_undo_note(note: &str) -> bool {
    note.starts_with("undo\u{1f}") || note.starts_with("undo2\u{1f}")
}

/// 换说话键、粘贴键，以及与 Typeless 的协同模式。
fn apply_bindings(cfg: &config::Config) {
    typeless::set_mode(typeless::active_mode(cfg));
    win::set_bindings(&cfg.talk_keys, &cfg.paste_keys);
}

fn show(app: &AppHandle, near: isize, c: Capsule) -> u64 {
    let g = OVERLAY.next();
    #[derive(Clone, Serialize)]
    struct View {
        #[serde(flatten)]
        content: Capsule,
        orb: u64,
        generation: u64,
        floating: bool,
        drag_id: u64,
        /// Typeless 也在录或在整理（它的录音条被藏起来了），胶囊左边画小球。
        typeless: bool,
    }
    let (mut place, orb) = placement(&c, OVERLAY.orb(), g);
    let keyboard = orb == 0 && matches!(c.state, CapsuleState::Listening | CapsuleState::Working);
    // 极快的第二次点击也要先把原生窗口摆好。处理中保留原拖动 ID。
    let initial = keyboard && c.state == CapsuleState::Listening;
    if matches!(c.state, CapsuleState::Error | CapsuleState::Toast | CapsuleState::Card) && OVERLAY.drag() != 0 {
        place = win::Placement::NearOverlay;
    }
    if initial || !keyboard {
        OVERLAY.drag.store(if initial { g } else { 0 }, Ordering::Release);
    }
    let drag_id = OVERLAY.drag();
    let floating = place == win::Placement::NearOverlay;
    OVERLAY.panel.store(if c.state == CapsuleState::Card { g } else { 0 }, Ordering::Release);
    OVERLAY.orb.store(orb, Ordering::Release);
    // 键盘录音、识别和整理共用固定窗口，拖走以后不会被进度消息拉回原位。
    let has_undo = c.state == CapsuleState::Toast && is_undo_note(&c.note);
    let (w, h) = match c.state {
        CapsuleState::Ball => BALL_SIZE,
        CapsuleState::Card => panel_size(false),
        CapsuleState::Toast if has_undo => ((c.text.chars().count() as f64 * 15. + 170.).clamp(320., 560.), 64.),
        CapsuleState::Error if c.note=="retry" => CAPSULE_SIZE,
        CapsuleState::Error | CapsuleState::Toast if floating => ((c.text.chars().count() as f64 * 15. + 82.).clamp(148., 388.), 48.),
        CapsuleState::Error => (448.0, 96.0),
        CapsuleState::Toast => (432.0, 88.0),
        _ => capsule_window_size_for(typeless::hiding() || typeless::bar_active()),
    };
    let app_ui = app.clone();
    let _ = app.run_on_main_thread(move || {
        if OVERLAY.generation() != g && !(initial && OVERLAY.drag() == g) { return; }
        if let (Some(hwnd), Some(win_w)) = (capsule_hwnd(&app_ui), app_ui.get_webview_window("capsule")) {
            win::show_capsule(hwnd, near, w, h, win_w.scale_factor().unwrap_or(1.), place);
            let _ = app_ui.emit_to("capsule", "capsule", View { content: c, orb, generation: g, floating, drag_id, typeless: typeless::bar_active() });
        }
    });
    g
}

fn hide(app: &AppHandle) {
    OVERLAY.panel.store(0, Ordering::Release);
    OVERLAY.drag.store(0, Ordering::Release);
    OVERLAY.orb.store(0, Ordering::Release);
    let g = OVERLAY.next();
    let _ = app.emit_to("capsule", "capsule", Capsule { state: CapsuleState::Hidden, ..Default::default() });
    let app_ui = app.clone();
    let _ = app.run_on_main_thread(move || {
        if OVERLAY.generation() != g { return; }
        if let Some(h) = capsule_hwnd(&app_ui) {
            win::hide_capsule(h);
        }
    });
}

fn hide_later(app: &AppHandle, g: u64, after: Duration) {
    if OVERLAY.panel() == g { return; }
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

/// 手机来了东西说一声；正在录音、处理或者摊着结果卡时不打断。
pub(crate) fn tell(app: &AppHandle, text: String) {
    if !win::is_busy() && OVERLAY.panel.load(Ordering::Acquire) == 0 && OVERLAY.orb() == 0 {
        show_toast(app, win::foreground(), text, Duration::from_millis(3200));
    }
}

/// 改词学词提示：自动入库的词带「撤销」按钮（附精确凭据），多留 5.5 秒方便一键撤回。
fn show_learned_toast(app: &AppHandle, near: isize, note: learn::Note) {
    let (note_field, after) = if !note.receipts.is_empty() {
        let payload = serde_json::to_string(&note.receipts).unwrap_or_default();
        (format!("undo2\u{1f}{payload}"), Duration::from_millis(5500))
    } else if let Some((wrong, right)) = &note.undo {
        (format!("undo\u{1f}{wrong}\u{1f}{right}"), Duration::from_millis(5500))
    } else {
        (String::new(), Duration::from_millis(2800))
    };
    let g = show(app, near, Capsule { state: CapsuleState::Toast, text: note.text, note: note_field });
    hide_later(app, g, after);
}

#[tauri::command]
fn undo_learned(
    app: AppHandle,
    wrong: Option<String>,
    right: Option<String>,
    receipts: Option<String>,
) -> Result<dict::WordsFile, String> {
    let words = if let Some(raw) = receipts.filter(|s| !s.trim().is_empty()) {
        let parsed: Vec<dict::UndoWordOp> =
            serde_json::from_str(&raw).map_err(|e| format!("撤销凭据格式错误：{e}"))?;
        dict::undo_receipts(&parsed)?
    } else {
        dict::undo_correction(wrong.as_deref().unwrap_or(""), right.as_deref().unwrap_or(""))?
    };
    let _ = app.emit("words-updated", words.clone());
    Ok(words)
}

fn open_clipboard_retry() -> Result<arboard::Clipboard, &'static str> {
    for attempt in 0..3 {
        if let Ok(cb) = arboard::Clipboard::new() {
            return Ok(cb);
        }
        if attempt < 2 {
            std::thread::sleep(Duration::from_millis(25));
        }
    }
    Err("剪贴板打不开")
}

fn set_clipboard_retry(cb: &mut arboard::Clipboard, text: &str) -> Result<(), &'static str> {
    for attempt in 0..3 {
        if cb.set_text(text.to_string()).is_ok() {
            return Ok(());
        }
        if attempt < 2 {
            std::thread::sleep(Duration::from_millis(25));
        }
    }
    Err("剪贴板写不进去")
}

fn copy_to_clipboard(text: &str) -> bool {
    open_clipboard_retry()
        .and_then(|mut cb| set_clipboard_retry(&mut cb, text))
        .is_ok()
}

/// 极速无阻塞粘贴：写入剪贴板（3×25ms 退避重试防瞬时锁占用）→ 12ms 后发 Ctrl+V → 立刻返回让胶囊秒隐；
/// 若 `restore` 为 true，后台线程 260ms 后按系统剪贴板序号校验无新复制再还原原剪贴板文字。
fn paste_text_fast(text: &str, restore: bool, valid: impl FnOnce() -> bool) -> Result<(), &'static str> {
    let mut cb = open_clipboard_retry()?;
    let prev = if restore {
        cb.get_text().ok().map(Ok).or_else(|| cb.get_image().ok()
            .filter(|i| i.bytes.len() <= 32*1024*1024).map(|i| Err(i)))
    } else {None};
    clipboard::passing(text, true);
    if let Some(Ok(t)) = &prev {
        clipboard::passing(t, false);
    }
    set_clipboard_retry(&mut cb, text)?;
    let seq_after = win::clipboard_seq();
    clipboard::mark_own();
    drop(cb);
    std::thread::sleep(Duration::from_millis(12));
    let sent = valid() && win::clipboard_seq() == seq_after && win::send_paste();
    if let Some(p) = prev.filter(|_| sent) {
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
                        if win::clipboard_seq() == seq_after {
                            let _ = match p {Ok(t) => cb2.set_text(t), Err(i) => cb2.set_image(i)};
                            clipboard::mark_own();
                        }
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
    /// 录音和处理期间一直是 `Some`；交付后提前放下，或者 `Recording` 丢掉（取消、收尾的任一出口）时放下 `BUSY`。
    busy: Option<win::Busy>,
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
    /// 已识别并完成规则规范化+确定性词典替换的段落（用于 Esc 用原文或整理拼接），收尾时尾段也并进来。
    committed_aliased: Vec<String>,
    /// 已命中的词典词。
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
    /// 边说边整理好的前文（见 `valley_text::rolling`）。
    rolling: Mutex<Rolling>,
    /// 正在并进来的这一段是不是云端识别的。
    cloud_piece: bool,
    /// 有一段是云端识别的：整段不再交给 DeepSeek 整理。
    by_cloud: bool,
}

impl Recording {
    /// 麦克风刚打开时的新录音，拿着 `BUSY`。其余字段由调用方按需填。
    fn new(cfg: config::Config, target: isize, opened: Instant) -> Self {
        Recording {
            busy: Some(win::Busy::hold()),
            started: std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_millis() as i64,
            raw_parts: Vec::new(),
            target,
            field: None,
            from_ball: false,
            screen: Default::default(),
            id: NEXT_SESSION.fetch_add(1, Ordering::Relaxed),
            cfg,
            defer_tail: false,
            t0: opened,
            fresh: true,
            seg_start: 0,
            pending: None,
            next_cut: opened + Duration::from_secs(audio::SEGMENT_SECONDS as u64),
            mic_open_ms: 0,
            committed_aliased: Vec::new(),
            committed_hits: Vec::new(),
            mic_name: String::new(),
            focus_app: String::new(),
            max_gain_db: 0.0,
            diag: false,
            diag_rate: 0,
            diag_segs: Vec::new(),
            lead: 0,
            last_raw: String::new(),
            rolling: Default::default(),
            cloud_piece: false,
            by_cloud: false,
        }
    }

    /// 又定稿了一段：说话的时候就把前文整理掉，松键后只剩最后几句。
    fn polish_ahead(&self) {
        if self.cfg.mode != Mode::Deep || !self.cfg.api_ready() || self.cfg.cloud().always() { return; }
        let style = self.cfg.style_for_app(&self.focus_app);
        if style == polish::PolishStyle::Faithful || !self.rolling.lock().unwrap().idle() { return; }
        let faithful = text::join_parts(&self.committed_aliased);
        let ask = self.ask(faithful, style);
        self.rolling.lock().unwrap().advance(ask);
    }

    fn ask(&self, faithful: String, style: polish::PolishStyle) -> Ask {
        let api = self.cfg.deep_api();
        Ask {
            terms: if api.ready() { dict::with(|d| pipeline::terms(d, &faithful)) } else { Vec::new() },
            // 屏幕长了按和这次口述的相关度挑行（valley_text::screen::pick_lines），仍然最多 DEEP_SCREEN_MAX 字。
            screen: self.screen.get().map(|_| self.screen.deep_for(&faithful)).unwrap_or_default(),
            api,
            faithful,
            hits: self.committed_hits.clone(),
            style,
        }
    }

    /// 一段识别原文做词典替换；云端识别的只换词典词，其余原样保留。
    fn aliased(&self, raw: &str, overlapped: bool) -> pipeline::Segment {
        let each = if self.cloud_piece { pipeline::cloud_segment } else { pipeline::segment };
        dict::with(|d| each(d, &self.last_raw, raw, overlapped))
    }

    /// 记下刚收到的这一段是哪边识别的，要在并进来之前调。
    fn mark_source(&mut self, by_cloud: bool) {
        self.cloud_piece = by_cloud;
        self.by_cloud |= by_cloud;
    }

    /// 提交一段去识别：手动选了云端就走云端，否则走本地。
    fn submit(&self, decoder: &Decoder, samples: Vec<f32>, rate: u32, live: bool) -> Pending {
        let request = [self.id, self.seg_start as u64];
        let cloud = self.cfg.cloud();
        if cloud.always() {
            decoder.submit_cloud(cloud, samples, rate, ASR_STYLE, request, live)
        } else {
            decoder.submit(samples, rate, ASR_STYLE, request, live)
        }
    }

    /// 本地太慢时要不要让云端接手。忠实听写不联网，不算。
    fn can_rescue(&self) -> bool {
        self.cfg.mode == Mode::Deep && self.cfg.cloud().fallback()
    }

    fn commit_segment(&mut self, result: decode::Outcome, consumed: usize) {
        // 开头重叠的部分上一段已经算过，游标只前进新的样本。
        let lead = std::mem::take(&mut self.lead).min(consumed);
        let consumed = consumed - lead;
        match result {
            Ok(Decoded::Piece(mut piece)) => {
                self.max_gain_db = self.max_gain_db.max(piece.gain_db);
                let seg = self.aliased(&piece.text, lead > 0);
                self.last_raw = std::mem::replace(&mut piece.text, seg.raw);
                self.add_hits(seg.hits);
                if !seg.aliased.is_empty() {
                    self.raw_parts.push(piece.text.clone());
                    let end_s = (self.seg_start + consumed) as f64 / self.diag_rate.max(1) as f64;
                    self.trace("segment", end_s, &piece, &seg.aliased);
                    self.committed_aliased.push(seg.aliased);
                }
            }
            Ok(Decoded::Empty) => {}
            Ok(Decoded::Deferred) | Err(_) => {
                self.defer_tail = true;
                return;
            }
        }
        self.seg_start += consumed;
    }

    /// 尾段从缓冲里哪个样本开始（缓冲开头是全程第 `base` 个样本），以及开头带了多少上一段的末尾。
    /// 尾段同样带上前一段末尾，识别后去掉重复（见 `text::drop_overlap`）。
    fn tail_start(&self, base: usize, len: usize, rate: u32) -> (usize, usize) {
        let committed_at = self.seg_start.saturating_sub(base).min(len);
        let lead = if self.seg_start > 0 && !self.committed_aliased.is_empty() {
            audio::overlap_samples(rate).min(committed_at)
        } else { 0 };
        (committed_at - lead, lead)
    }

    /// 尾段识别结果并进来：和分段一样去重叠、规范化、词典替换；空白结果不算一段。
    fn commit_tail(&mut self, mut piece: Piece, overlapped: bool, end_s: f64) {
        self.max_gain_db = self.max_gain_db.max(piece.gain_db);
        let seg = self.aliased(&piece.text, overlapped);
        // 历史和诊断里的识别原文和前面各段一样记去掉重叠后的。
        piece.text = seg.raw;
        self.raw_parts.push(piece.text.clone());
        self.trace("tail", end_s, &piece, &seg.aliased);
        self.add_hits(seg.hits);
        if !seg.aliased.trim().is_empty() {
            self.committed_aliased.push(seg.aliased);
        }
    }

    fn add_hits(&mut self, hits: Vec<String>) {
        for h in hits {
            if !self.committed_hits.contains(&h) { self.committed_hits.push(h); }
        }
    }

    /// 云端先认出来了：丢掉本地认到一半的，整段换成云端的。返回忠实成品、识别耗时和要交付的文字。
    fn adopt(&mut self, got: &Rescued, total_s: f64) -> (String, u64, Polished) {
        let done = dict::with(|d| pipeline::cloud(d, &got.segments));
        self.raw_parts = got.segments.iter().map(|s| s.0.clone()).collect();
        self.committed_aliased = done.parts;
        self.committed_hits = done.hits;
        self.diag_segs.clear();
        self.seg_start = 0;
        let piece = Piece { text: self.raw_parts.join(" "), ms: got.ms, gain_db: 0.0 };
        self.trace("cloud", total_s, &piece, &done.text);
        let text = dict::with(|d| d.snippet(&self.raw_parts.join(""))).unwrap_or_else(|| done.text.clone());
        (done.text, got.ms, Polished { text, style: polish::PolishStyle::Faithful, ..Default::default() })
    }

    /// 诊断和历史里记一段识别。
    fn trace(&mut self, kind: &str, end_s: f64, piece: &Piece, aliased: &str) {
        if !(self.diag || self.cfg.keep_history) { return; }
        let r = self.diag_rate.max(1) as f64;
        self.diag_segs.push(serde_json::json!({
            "kind": kind,
            "start_s": ((self.seg_start as f64 / r) * 100.0).round() / 100.0,
            "end_s": (end_s * 100.0).round() / 100.0,
            "asr_ms": piece.ms,
            "gain_db": (piece.gain_db * 10.0).round() / 10.0,
            "raw_asr": piece.text,
            "aliased": aliased,
        }));
    }

    fn tick(&mut self, rec: &audio::Recorder, decoder: &Decoder) {
        if self.pending.is_some() { return; }
        let now = Instant::now();
        if self.defer_tail || now < self.next_cut || !(decoder.ready() || self.cfg.cloud().always()) { return; }
        self.next_cut = now + Duration::from_millis(200);
        match rec.take_segment_if_ready(self.seg_start, self.diag || self.can_rescue()) {
            Cut::Wait => {}
            Cut::Audio { samples, rate, lead } => {
                self.diag_rate = rate;
                self.lead = lead;
                self.pending = Some(self.submit(decoder, samples, rate, true));
            }
        }
    }
}

/// 等识别或润色时，取消优先于同时到达的模型结果。Esc 要原文时仍等识别，跳过润色。
struct Finishing<'a> {
    events: &'a mpsc::Receiver<Ev>,
    esc_raw: bool,
    raw: bool,
    /// 云端兜底：设了才会在本地太慢时启动。
    rescue: Option<Rescue>,
    /// 云端先认出来的结果。
    rescued: Option<Rescued>,
    /// 识别早就好了，整理一直没回来，不等了。
    gave_up: bool,
}

/// 等待提前结束的原因。
#[derive(Debug)]
enum Halt {
    Cancelled,
    /// 云端先好了，结果在 `Finishing::rescued`。
    Rescued,
}

use Halt::Cancelled;

/// 整段录音：已经归档的前半截（16 kHz）和还在缓冲里的后半截（原采样率）。
struct Take {
    prefix: Vec<f32>,
    rest: Vec<f32>,
    rate: u32,
}

type CloudReply = (Result<Vec<(String, bool)>, String>, u64);

struct Rescue {
    /// 胶囊上提示「转云端」用；测试里没有。
    notify: Option<(AppHandle, isize)>,
    cloud: CloudAsr,
    take: Arc<Take>,
    released: Instant,
    due: Instant,
    /// 到时限时已经在整理，再多等这么久；用过就清空。
    grace: Option<Duration>,
    /// 已经启动：原因、松键后多久启动的、结果从哪收。
    flight: Option<(&'static str, u64, mpsc::Receiver<CloudReply>)>,
}

#[derive(Debug)]
struct Rescued {
    segments: Vec<(String, bool)>,
    ms: u64,
    why: &'static str,
    after_ms: u64,
}

impl Rescue {
    fn new(cloud: CloudAsr, take: Arc<Take>, released: Instant, audio_s: f64, notify: Option<(AppHandle, isize)>) -> Self {
        let audio = Duration::from_secs_f64(audio_s.max(0.0));
        let (due, grace) = (released + cloud.patience(audio), Some(cloud.grace(audio)));
        Self { notify, cloud, take, released, due, grace, flight: None }
    }

    /// 把整段录音发给云端。已经发过就不再发。
    fn launch(&mut self, why: &'static str) {
        if self.flight.is_some() { return; }
        if let Some((app, target)) = &self.notify {
            show(app, *target, Capsule { state: CapsuleState::Working, note: "转云端".into(), ..Default::default() });
        }
        let (tx, rx) = mpsc::bounded(1);
        self.flight = Some((why, self.released.elapsed().as_millis() as u64, rx));
        let (cloud, take) = (self.cloud.clone(), self.take.clone());
        std::thread::spawn(move || {
            let started = Instant::now();
            let mut pcm = take.prefix.clone();
            pcm.extend(audio::resample(&take.rest, take.rate));
            let cloud = CloudAsr { vocab: dict::hot_words(), ..cloud };
            let got = cloud.whole(&pcm);
            let _ = tx.send((got, started.elapsed().as_millis() as u64));
        });
    }
}

impl Finishing<'_> {
    fn new(events: &mpsc::Receiver<Ev>, esc_raw: bool) -> Finishing<'_> {
        Finishing { events, esc_raw, raw: false, rescue: None, rescued: None, gave_up: false }
    }

    fn handle(&mut self, event: Ev) -> Result<(), Halt> {
        match event {
            Ev::Key(Key::Esc, _) if self.esc_raw => self.raw = true,
            Ev::Key(Key::Esc, _) | Ev::CapsuleCancel => return Err(Cancelled),
            _ => {}
        }
        Ok(())
    }

    fn capture_tail(&mut self, duration: Duration) -> Result<(), Halt> {
        let until = Instant::now() + duration;
        while let Ok(event) = self.events.recv_deadline(until) {
            self.handle(event)?;
        }
        Ok(())
    }

    fn wait<T>(&mut self, reply: &mpsc::Receiver<T>, polishing: bool) -> Result<Option<T>, Halt> {
        loop {
            if polishing && self.raw { return Ok(None); }
            let (due, cloud) = match &self.rescue {
                Some(Rescue { flight: Some((_, _, rx)), .. }) => (mpsc::never(), rx.clone()),
                Some(r) => (mpsc::at(r.due), mpsc::never()),
                None => (mpsc::never(), mpsc::never()),
            };
            mpsc::select_biased! {
                recv(self.events) -> event => self.handle(event.map_err(|_| Cancelled)?)?,
                recv(reply) -> result => return Ok(result.ok()),
                recv(cloud) -> got => if self.landed(got.ok()) { return Err(Halt::Rescued) },
                recv(due) -> _ => if let Some(r) = &mut self.rescue {
                    // 已经认出来了，慢的是整理：重新识别没有用，再等一会儿就交付识别原话。
                    match r.grace.take() {
                        _ if !polishing => r.launch("slow"),
                        Some(more) => r.due += more,
                        None => {
                            self.gave_up = true;
                            return Ok(None);
                        }
                    }
                },
            }
        }
    }

    /// 云端回来了。失败或没听到人声时撤掉兜底，继续等本地。
    fn landed(&mut self, got: Option<CloudReply>) -> bool {
        let Some(Rescue { flight: Some((why, after_ms, _)), .. }) = self.rescue.take() else { return false };
        match got {
            Some((Ok(segments), ms)) if !segments.is_empty() => {
                self.rescued = Some(Rescued { segments, ms, why, after_ms });
                true
            }
            Some((Err(e), _)) => {
                eprintln!("云端兜底失败：{e}");
                false
            }
            _ => false,
        }
    }

    /// 本地识别报错了，改等云端。返回云端有没有认出来。
    fn fall_back(&mut self) -> Result<bool, Halt> {
        let Some(r) = &mut self.rescue else { return Ok(false) };
        r.launch("failed");
        let rx = r.flight.as_ref().unwrap().2.clone();
        loop {
            mpsc::select_biased! {
                recv(self.events) -> event => self.handle(event.map_err(|_| Cancelled)?)?,
                recv(rx) -> got => return Ok(self.landed(got.ok())),
            }
        }
    }

    fn decode(&mut self, pending: &Pending) -> Result<decode::Outcome, Halt> {
        Ok(self.wait(&pending.rx, false)?.unwrap_or_else(|| Err("识别线程已退出".into())))
    }
}

/// 两种模式都用 Clean：41 条个人长短集实测，Cohere 2.0 Clean 相对 Verbatim 在长段 8 胜 22 平 0 负、覆盖率与相似度双升且略快。
const ASR_STYLE: Style = Style::Clean;

/// 无输入框或切窗时的剪贴板交付形态：短句出 Toast，长句出带预览的结果卡。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NonEditableAction {
    Toast,
    Card,
}

fn non_editable_action(text: &str) -> NonEditableAction {
    if text.chars().count() <= 40 { NonEditableAction::Toast } else { NonEditableAction::Card }
}

/// 交付目标判定（纯逻辑，供单测锁死）：
/// - 录音中途切窗不拦：以松键时刻快照的 `release_target` 为准；
/// - 松键后到整理完成前若用户已切到别的窗口，绝不自动粘贴进新窗口，转入剪贴板安全交付。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TargetCheck {
    /// 目标未变，可按当前前台焦点继续探测并写入。
    Ready(isize),
    /// 松键后前台已切到别的窗口，禁止自动粘贴。
    Switched { current_fg: isize },
}

fn resolve_release_target(start_target: isize, current_fg: isize, overlay_hwnd: isize, from_ball: bool) -> isize {
    if from_ball {
        return start_target;
    }
    if current_fg != 0 && current_fg != overlay_hwnd {
        current_fg
    } else {
        start_target
    }
}

fn check_delivery_target(release_target: isize, current_fg: isize, overlay_hwnd: isize) -> TargetCheck {
    let fg = if current_fg != 0 && current_fg != overlay_hwnd { current_fg } else { 0 };
    if release_target != 0 && fg != 0 && fg != release_target {
        TargetCheck::Switched { current_fg: fg }
    } else {
        TargetCheck::Ready(if fg != 0 { fg } else { release_target })
    }
}

fn tail_failure_message(error: &str, partial: String, copy: impl FnOnce(&str) -> bool) -> Capsule {
    if partial.is_empty() {
        return Capsule { state: CapsuleState::Error, text: format!("识别失败：{error}"), note: "no-copy".into() };
    }
    let note = if copy(&partial) { "末段失败 · 已复制前文" } else { "末段失败 · 复制失败，请重试" };
    Capsule { state: CapsuleState::Card, text: partial, note: note.into() }
}

/// 复制到剪贴板并如实反馈：仅在 `copied == true` 时展示「已复制」提示，复制失败必弹结果卡报错。
fn finish_clipboard_delivery(
    app: &AppHandle,
    near: isize,
    text: &str,
    copied: bool,
    ok_toast: &str,
    ok_card_note: &str,
    ok_toast_tag: &'static str,
    ok_card_tag: &'static str,
    fail_note: &str,
    force_card: bool,
) -> &'static str {
    if !copied {
        show(app, near, Capsule {
            state: CapsuleState::Card,
            text: text.to_owned(),
            note: fail_note.to_owned(),
        });
        return "card:clipboard-err";
    }
    if !force_card && non_editable_action(text) == NonEditableAction::Toast {
        show_toast(app, near, ok_toast, Duration::from_millis(2600));
        ok_toast_tag
    } else {
        show(app, near, Capsule {
            state: CapsuleState::Card,
            text: text.to_owned(),
            note: ok_card_note.to_owned(),
        });
        ok_card_tag
    }
}

/// 把文字按松键时锁定的 `release_target` 交付，返回（交付标签、焦点描述、实际交付窗口句柄）。
/// 录音中途切窗照常跟随松键时刻的前台；松键后到整理完成前若又切到别的窗口，拒绝错窗粘贴并安全复制。
fn deliver_final(
    app: &AppHandle,
    uia: Option<&win::Uia>,
    release_target: isize,
    text: &str,
    extra_toast: &str,
    allow_learn: bool,
    from_ball: bool,
) -> (&'static str, String, isize) {
    let overlay = win::overlay_hwnd();
    let eff_target = match check_delivery_target(release_target, win::foreground(), overlay) {
        TargetCheck::Switched { current_fg } => {
            let copied = copy_to_clipboard(text);
            let tag = finish_clipboard_delivery(
                app,
                current_fg,
                text,
                copied,
                "窗口已切换 · 已复制 · Ctrl+V",
                "窗口已切换 · 已复制",
                "clipboard:switched",
                "card:switched",
                "窗口已切换 · 复制失败",
                false,
            );
            return (tag, "switched".into(), current_fg);
        }
        TargetCheck::Ready(t) => t,
    };
    let same_now = || eff_target == 0 || {
        let fg = win::foreground();
        fg == eff_target || fg == overlay
    };

    let (focus, focus_desc) = uia
        .map(|u| u.probe(eff_target))
        .unwrap_or((Focus::Unknown, "no-uia".into()));
    trace!("焦点探测：{focus:?} ({focus_desc})");

    if focus == Focus::Password {
        show_toast(app, eff_target, "密码框不自动写入", Duration::from_millis(2500));
        return ("blocked:password", focus_desc, eff_target);
    }
    if win::is_uipi_blocked(eff_target) {
        let tag = finish_clipboard_delivery(app,eff_target,text,copy_to_clipboard(text),
            "管理员窗口 · 已复制 · Ctrl+V","管理员窗口 · 已复制","clipboard:uipi","card:uipi","管理员窗口 · 复制失败",false);
        return (tag,focus_desc,eff_target);
    }
    if focus == Focus::NotEditable || (from_ball && focus != Focus::Editable) {
        let copied = copy_to_clipboard(text);
        let tag = finish_clipboard_delivery(
            app,
            eff_target,
            text,
            copied,
            "无输入框 · 已复制 · Ctrl+V",
            "无输入框 · 已复制",
            "clipboard:not-editable",
            "card:copied",
            "无输入框 · 复制失败",
            false,
        );
        return (tag, focus_desc, eff_target);
    }

    if !win::wait_modifiers_released() || !same_now() {
        let copied = copy_to_clipboard(text);
        let tag = finish_clipboard_delivery(
            app,
            eff_target,
            text,
            copied,
            "",
            "未写入 · 已复制",
            "card:not-ready",
            "card:not-ready",
            "未写入 · 复制失败",
            true,
        );
        return (tag, focus_desc, eff_target);
    }

    let restore = focus == Focus::Editable;
    let field = if allow_learn && eff_target != 0 && config::learning_enabled() {
        let id = uia.and_then(win::Uia::field_id);
        if id.is_none() {
            learn::log_line(app, &format!("拿不到输入框标识，这次不学词 app={}", win::exe_name(eff_target)));
        }
        id
    } else {
        None
    };
    match paste_text_fast(text, restore, same_now) {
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
            let tag = if restore { "paste:editable" } else { "paste:unknown" };
            (tag, focus_desc, eff_target)
        }
        Err(why) => {
            show(app, eff_target, Capsule {
                state: CapsuleState::Card, text: text.to_string(), note: why.into(),
            });
            ("card:clipboard-err", focus_desc, eff_target)
        }
    }
}

/// 停麦克风这一步拿到的东西。
struct Stopped {
    /// 松键那一刻锁定的目标窗口（允许录音中途切窗，但不允许松键后切窗错贴）。
    release_target: isize,
    retry:Option<u64>,
    /// 还没识别的尾段（16 kHz）和它开头带了多少上一段的样本（原采样率）。
    tail_16k: Vec<f32>,
    tail_lead: usize,
    rate: u32,
    total_audio_s: f64,
    /// 诊断要留的整段原音（原采样率）和开录前的预录（16 kHz）。
    saved_audio: Option<Vec<f32>>,
    prefix: Vec<f32>,
    /// 云端兜底要发的整段录音，重试时还用得上。
    take: Option<Arc<Take>>,
    capture_ms: u128,
    segment_wait_ms: u128,
    stop_ms: u128,
}

/// 整理这一步的结果；忠实模式或 Esc 用原文时就是识别结果本身。
#[derive(Default)]
struct Polished {
    text: String,
    toast: String,
    guard_reasons: Vec<String>,
    usage: Option<polish::ApiUsage>,
    chunks: Vec<polish::ChunkTrace>,
    candidates: Vec<String>,
    style: polish::PolishStyle,
    ms: u128,
}

/// 交付这一步的结果和计时，写历史、日志用。
struct Delivered {
    how: &'static str,
    focus: String,
    delivered_hwnd: isize,
    asr_ms: u64,
    esc_raw: bool,
    released: Instant,
    t_deliver: Instant,
}

/// 主控线程：录音的开始、取消、收尾，悬浮球，粘贴上一条。所有事件都从 `rx` 进来，按顺序处理。
struct FailedTake {
    generation:u64,
    expires:Instant,
    recording:Recording,
    stopped:Stopped,
}

struct Controller {
    failed_take:Option<FailedTake>,
    app: AppHandle,
    rx: mpsc::Receiver<Ev>,
    rec: audio::Recorder,
    decoder: Decoder,
    uia: Option<win::Uia>,
    recording: Option<Recording>,
    /// 摇鼠标弹出、还没点的悬浮球。
    ball: Option<Offer>,
    /// 摇过鼠标，到点出球。
    pending_orb: Option<(isize, Instant)>,
    /// 录音时下一次刷新波形的时间。
    next_level: Instant,
}

/// 全进程共用同一个常驻识别队列：电脑本机听写和局域网手机协同识别都进这个已预热的队列。
static SHARED_DECODER: std::sync::OnceLock<Decoder> = std::sync::OnceLock::new();

pub(crate) fn shared_decoder() -> Decoder {
    SHARED_DECODER.get_or_init(Decoder::start).clone()
}

fn controller(app: AppHandle, rx: mpsc::Receiver<Ev>) {
    Controller {
        app,
        rx,
        rec: audio::Recorder::new(),
        decoder: shared_decoder(),
        uia: win::Uia::new(),
        recording: None,
        failed_take:None,
        ball: None,
        pending_orb: None,
        next_level: Instant::now(),
    }
    .run();
}

impl Controller {
    fn run(mut self) {
        loop {
            match self.next_event() {
                Ok(ev) => self.on_event(ev),
                Err(RecvTimeoutError::Timeout) => self.on_timeout(),
                Err(RecvTimeoutError::Disconnected) => break,
            }
        }
    }

    /// 非录音态永久等待事件，录音时才驱动 40ms 波形和 200ms 分段检查。
    fn next_event(&mut self) -> Result<Ev, RecvTimeoutError> {
        loop {
            let Some(st) = &mut self.recording else {
                return match self.pending_orb {
                    Some((_, due)) => self.rx.recv_deadline(due),
                    None => self.rx.recv().map_err(|_| RecvTimeoutError::Disconnected),
                };
            };
            let Some(pending) = st.pending.as_ref() else {
                return self.rx.recv_deadline(self.next_level);
            };
            // 一拿到分段结果便开始整理，不等下一次电平刷新。
            mpsc::select_biased! {
                recv(self.rx) -> event => return event.map_err(|_| RecvTimeoutError::Disconnected),
                recv(pending.rx) -> out => {
                    let (consumed, by_cloud) = (pending.consumed, pending.by_cloud());
                    st.pending = None;
                    st.mark_source(by_cloud);
                    st.commit_segment(out.unwrap_or_else(|_| Err("识别线程已退出".into())), consumed);
                    st.polish_ahead();
                },
                default(self.next_level.saturating_duration_since(Instant::now())) => return Err(RecvTimeoutError::Timeout),
            }
        }
    }

    fn on_event(&mut self, ev: Ev) {
        match ev {
            Ev::Retry(g) => {
                if self.failed_take.as_ref().is_some_and(|f| f.generation==g && OVERLAY.generation()==g && Instant::now()<f.expires) {
                    let mut f=self.failed_take.take().unwrap();
                    f.recording.busy=Some(win::Busy::hold());
                    show(&self.app,f.recording.target,Capsule { state:CapsuleState::Working,note:"识别中".into(),..Default::default()});
                    let rx=self.rx.clone();
                    let mut control=Finishing::new(&rx,f.recording.cfg.esc_raw);
                    let released=Instant::now();
                    if let Some(take)=f.stopped.take.clone() {
                        control.rescue=Some(Rescue::new(f.recording.cfg.cloud(),take,released,f.stopped.total_audio_s,Some((self.app.clone(),f.recording.target))));
                    }
                    self.complete(f.recording,f.stopped,released,control);
                }
            }
            Ev::Hide(g) => {
                if self.failed_take.as_ref().is_some_and(|f|f.generation==g) {self.failed_take=None;}
                if g == OVERLAY.generation() { hide(&self.app); }
            }
            Ev::Learned(window, note) => {
                if self.recording.is_none() && !OVERLAY.occupied() {
                    let near = if window == win::foreground() { window } else { win::foreground() };
                    show_learned_toast(&self.app, near, note);
                }
            }
            Ev::BallStart(at, id) => {
                if self.recording.is_some() || win::BUSY.load(Ordering::SeqCst) { return; }
                if self.ball.as_ref().is_none_or(|b| b.id != id) { return; }
                let offer = self.ball.take().unwrap();
                if id != OVERLAY.generation() { return; }
                if !config::get().shake_ball { return hide(&self.app); }
                self.pending_orb = None;
                self.start(at, Some(offer), true);
                if let Some(st) = &mut self.recording {
                    st.cfg.trigger = Trigger::Toggle;
                    st.fresh = false;
                }
            }
            Ev::BallDismiss(id) => {
                if let Some(Offer { id: generation, .. }) = self.ball {
                    if id != 0 && id != generation { return; }
                    self.ball = None;
                    if generation == OVERLAY.generation() { hide(&self.app); }
                }
            }
            Ev::CapsuleCancel => {
                self.failed_take=None;
                if self.recording.is_some() { self.cancel(true); } else { hide(&self.app); }
            }
            Ev::CapsuleDone(at) => self.finish(at, typeless::EndedBy::UiOrEsc),
            Ev::Key(k, at) => self.on_key(k, at),
        }
    }

    fn on_key(&mut self, k: Key, at: Instant) {
        trace!("按键 {k:?}");
        let trigger = self.recording.as_ref().map(|st| st.cfg.trigger).unwrap_or_else(|| config::get().trigger);
        let hold = trigger == Trigger::Hold;
        match k {
            Key::Shake => {
                if self.recording.is_some() || win::BUSY.load(Ordering::SeqCst)
                    || OVERLAY.orb() != 0 || at.elapsed() > Duration::from_millis(400) { return; }
                let target = win::foreground();
                if config::get().shake_ball && OVERLAY.panel() == 0 {
                    self.pending_orb = Some((target, at + BALL_DELAY));
                }
            }
            Key::TalkDown => {
                self.pending_orb = None;
                self.ball = None;
                if self.recording.is_none() {
                    OVERLAY.orb.store(0, Ordering::Release);
                    self.start(at, None, false);
                } else if !hold {
                    if self.recording.as_ref().is_some_and(|st| is_toggle_bounce(st.t0, at)) {
                        trace!("忽略开录 {}ms 内的重复说话键", at.saturating_duration_since(self.recording.as_ref().unwrap().t0).as_millis());
                        return;
                    }
                    self.finish(at, typeless::EndedBy::TalkKey);
                }
            }
            Key::TalkUp => {
                if hold {
                    self.finish(at, typeless::EndedBy::TalkKey);
                } else if let Some(st) = &mut self.recording {
                    st.fresh = false;
                }
            }
            Key::TalkAbort => {
                if hold || self.recording.as_ref().is_some_and(|st| st.fresh) { self.cancel(false); }
            }
            Key::Esc => self.cancel(true),
            Key::PasteLast => self.paste_last(),
        }
    }

    fn on_timeout(&mut self) {
        if let Some(st) = &mut self.recording {
            self.next_level = Instant::now() + Duration::from_millis(40);
            let _ = self.app.emit_to("capsule", "level", audio::level());
            st.tick(&self.rec, &self.decoder);
        } else if let Some((target, _)) = self.pending_orb.take() {
            self.offer_ball(target);
        }
    }

    fn offer_ball(&mut self, target: isize) {
        if target != win::foreground() || !config::get().shake_ball || OVERLAY.orb() != 0 { return; }
        let field = self.uia.as_ref().and_then(|u| {
            let el = u.focused()?;
            (u.probe(target).0 == Focus::Editable).then(|| win::field_id(&el)).flatten()
        });
        if target != win::foreground() || !self.rx.is_empty() { return; }
        let id = show(&self.app, target, Capsule { state: CapsuleState::Ball, ..Default::default() });
        self.ball = Some(Offer { id, window: target, field });
    }

    fn paste_last(&self) {
        if self.recording.is_some() { return; }
        let last = self.app.state::<Arc<Shared>>().last.lock().unwrap().clone();
        if last.is_empty() {
            show_toast(&self.app, win::foreground(), "还没有上一条听写记录", Duration::from_millis(1800));
            return;
        }
        win::swallow_alt_menu_if_held();
        let target = win::foreground();
        let _ = deliver_final(&self.app, self.uia.as_ref(), target, &last, "", false, false);
    }

    fn start(&mut self, pressed: Instant, offer: Option<Offer>, from_ball: bool) {
        self.failed_take=None;
        self.recording = self.open(pressed, offer, from_ball);
    }

    /// 打开麦克风开始一段录音。输入框变了、开不了麦克风、焦点在密码框时出提示，返回 None。
    fn open(&self, pressed: Instant, offer: Option<Offer>, from_ball: bool) -> Option<Recording> {
        let app = &self.app;
        learn::finish_watch();
        if !typeless::shared() || from_ball {
            win::swallow_alt_menu_if_held();
        }
        if let Some(o) = &offer { win::return_overlay_focus(o.window); }
        let near = win::foreground();
        let cfg = config::get();
        let field = offer.as_ref().and_then(|o| o.field.clone());
        if offer.as_ref().is_some_and(|o| o.window != near)
            || field.as_ref().is_some_and(|id| self.uia.as_ref().and_then(win::Uia::field_id).as_ref() != Some(id)) {
            let g = show(app, near, Capsule { state: CapsuleState::Error, text: "输入框已变化".into(), note: "no-copy".into() });
            hide_later(app, g, Duration::from_secs(2));
            return None;
        }
        let mic_name = match self.rec.start(&cfg) {
            Ok(name) => name,
            Err(e) => {
                let g = show(app, near, Capsule { state: CapsuleState::Error, text: e, note: "no-copy".into() });
                hide_later(app, g, Duration::from_secs(3));
                return None;
            }
        };
        let opened = Instant::now();
        let mut st = Recording::new(cfg, near, opened);
        if self.uia.as_ref().is_some_and(|u| u.probe(near).0 == Focus::Password) {
            let _ = self.rec.stop_raw();
            drop(st);
            show_toast(app, near, "密码框不录入", Duration::from_secs(2));
            return None;
        }
        let focus_app = win::exe_name(near);
        let style = st.cfg.style_for_app(&focus_app);
        if st.cfg.mode == Mode::Deep && st.cfg.api_ready() && !st.cfg.cloud().always() && style != polish::PolishStyle::Faithful {
            st.screen = context::capture(near);
        }
        typeless::session_started(st.id, !from_ball);
        show(app, near, Capsule { state: CapsuleState::Listening, ..Default::default() });
        st.field = field;
        st.from_ball = from_ball;
        st.diag = st.cfg.keep_history && diag_dir(app).is_some();
        st.mic_open_ms = opened.duration_since(pressed).as_millis();
        st.mic_name = mic_name;
        st.focus_app = focus_app;
        Some(st)
    }

    /// `by_user`：用户按了 × 或 Esc（不是说话键带上了别的键）。
    fn cancel(&mut self, by_user: bool) {
        let Some(st) = self.recording.take() else { return };
        st.screen.stop();
        typeless::session_ended(
            st.id,
            0,
            !st.from_ball,
            if by_user { typeless::EndedBy::UiOrEsc } else { typeless::EndedBy::TalkKey },
            st.cfg.trigger == Trigger::Toggle,
            st.cfg.talk_keys.clone(),
            st.t0.elapsed().as_millis() as u64,
        );
        log_keys(&self.app, "取消");
        let _ = self.rec.stop_raw();
        hide(&self.app);
    }

    /// 结束录音：停麦克风、识别尾段、整理、交付、记录。任一步被取消或没有内容就收起胶囊或出提示；
    /// 每个出口丢掉 `st` 时都会放下 `BUSY`。
    fn finish(&mut self, released: Instant, ended_by: typeless::EndedBy) {
        let Some(mut st) = self.recording.take() else { return };
        let rx = self.rx.clone();
        let mut control = Finishing::new(&rx, st.cfg.esc_raw);
        let Some(stopped) = self.stop(&mut st, released, ended_by, &mut control) else { return };
        self.complete(st,stopped,released,control);
    }

    fn complete(&mut self,mut st:Recording,mut stopped:Stopped,released:Instant,mut control:Finishing) {
        stopped.retry=None;
        let local = if control.rescued.is_none() { self.transcribe_tail(&mut st, &mut stopped, &mut control) } else { None };
        if local.is_none() && control.rescued.is_none() {
            if let Some(generation)=stopped.retry {
                st.busy=None;
                st.diag=false;
                stopped.saved_audio=None;
                stopped.prefix=Vec::new();
                let ttl=Duration::from_secs(180);
                self.failed_take=Some(FailedTake{generation,expires:Instant::now()+ttl,recording:st,stopped});
                hide_later(&self.app,generation,ttl);
            }
            return
        }
        stopped.tail_16k=Vec::new();
        let mut done = None;
        if let Some((faithful, asr_ms)) = local {
            match self.polish(&st, &stopped, &faithful, &mut control) {
                Ok(polished) => done = Some((faithful, asr_ms, polished)),
                Err(Halt::Rescued) => {}
                Err(Cancelled) => return hide(&self.app),
            }
        }
        let cloud = control.rescued.take();
        let Some((faithful, asr_ms, mut polished)) = done.or_else(|| cloud.as_ref().map(|c| st.adopt(c, stopped.total_audio_s))) else {
            return hide(&self.app);
        };
        // 交付前最后看一眼：整理期间按的 Esc、取消也算。
        for event in self.rx.try_iter() {
            if control.handle(event).is_err() { return hide(&self.app); }
        }
        if control.raw && polished.text != faithful {
            polished.text = faithful.clone();
            polished.toast = "已用识别原文".into();
            polished.guard_reasons.clear();
        }
        let t_deliver = Instant::now();
        let (how, focus, delivered_hwnd) = deliver_final(
            &self.app, self.uia.as_ref(), stopped.release_target, &polished.text, &polished.toast,
            st.cfg.learn, st.from_ball,
        );
        // 交付完就算处理完，后面写历史和日志时热键、悬浮球、Typeless 同步已经可以用。
        st.busy = None;
        if how == "blocked:password" { return; }
        *self.app.state::<Arc<Shared>>().last.lock().unwrap() = polished.text.clone();
        let done = Delivered { how, focus, delivered_hwnd, asr_ms, esc_raw: control.raw, released, t_deliver };
        self.record(st, stopped, faithful, polished, done, cloud);
    }

    /// 松键以后：先切处理态，多录 200ms 尾音，关麦克风，等还在识别的那一段，切出尾段。
    fn stop(&self, st: &mut Recording, released: Instant, ended_by: typeless::EndedBy, control: &mut Finishing) -> Option<Stopped> {
        let app = &self.app;
        if !typeless::shared() || st.from_ball {
            win::swallow_alt_menu_if_held();
        }
        st.screen.stop();
        // Typeless 在后台跟录：按会话挂载晚到粘贴拦截与录麦监测（悬浮球不进协同）。
        typeless::session_ended(
            st.id,
            st.started,
            !st.from_ball,
            ended_by,
            st.cfg.trigger == Trigger::Toggle,
            st.cfg.talk_keys.clone(),
            st.t0.elapsed().as_millis() as u64,
        );
        log_keys(app, "结束");
        let held = released.saturating_duration_since(st.t0);
        if st.from_ball {
            win::return_overlay_focus(st.target);
        }
        let release_target = resolve_release_target(st.target, win::foreground(), win::overlay_hwnd(), st.from_ball);

        // 按住模式误触秒松：不等尾音，立即关闭。
        if st.committed_aliased.is_empty() && st.cfg.trigger == Trigger::Hold && held < MIN_HOLD {
            let _ = self.rec.stop_raw();
            hide(app);
            return None;
        }

        // 先切处理态给用户即时反馈，同时多留 200ms 尾音防止最后一个字被截断。
        let note = if self.decoder.ready() || st.cfg.cloud().always() { "" } else { "识别模型装载中" };
        show(app, st.target, Capsule { state: CapsuleState::Working, note: note.into(), ..Default::default() });
        if control.capture_tail(Duration::from_millis(TAIL_CAPTURE_MS)).is_err() {
            let _ = self.rec.stop_raw();
            hide(app);
            return None;
        }

        // 在等待分段结果之前关闭麦克风并固定尾音边界，不把推理耗时录进下一段。
        let (all_raw, rate, base, prefix) = self.rec.stop_buffer();
        let capture_ms = released.elapsed().as_millis();
        let t_pending = Instant::now();
        let total_audio_s = (base + all_raw.len()) as f64 / rate.max(1) as f64;
        let take = st.can_rescue().then(|| Arc::new(Take { prefix: prefix.clone(), rest: all_raw.clone(), rate }));
        if let Some(take) = take.clone() {
            control.rescue = Some(Rescue::new(st.cfg.cloud(), take, released, total_audio_s, Some((app.clone(), st.target))));
        }
        if let Some(pending) = st.pending.take() {
            match control.decode(&pending) {
                Ok(result) => {
                    st.mark_source(pending.by_cloud());
                    st.commit_segment(result, pending.consumed);
                }
                Err(Halt::Rescued) => {}
                Err(Cancelled) => {
                    hide(app);
                    return None;
                }
            }
        }
        let segment_wait_ms = t_pending.elapsed().as_millis();

        let (from, tail_lead) = st.tail_start(base, all_raw.len(), rate);
        let tail_16k = audio::resample(&all_raw[from..], rate);
        let saved_audio = st.diag.then_some(all_raw);
        if st.committed_aliased.is_empty() && st.seg_start == 0 && tail_16k.len() < 4800 {
            typeless::allow_paste_for(st.id);
            hide(app);
            return None;
        }
        Some(Stopped {
            retry:None,
            release_target, tail_16k, tail_lead, rate, total_audio_s, saved_audio, prefix, take,
            capture_ms, segment_wait_ms, stop_ms: released.elapsed().as_millis(),
        })
    }

    /// 识别尾段，和前面各段拼成忠实成品，返回它和尾段识别耗时。失败或没听到说话时出提示，返回 None。
    fn transcribe_tail(&self, st: &mut Recording, stopped: &mut Stopped, control: &mut Finishing) -> Option<(String, u64)> {
        let app = &self.app;
        let tail = if stopped.tail_16k.is_empty() {
            Ok(Decoded::Empty)
        } else {
            let samples = if stopped.tail_16k.len() <= 120*16000 {stopped.tail_16k.clone()} else {std::mem::take(&mut stopped.tail_16k)};
            let pending = st.submit(&self.decoder, samples, 16000, false);
            match control.decode(&pending) {
                Ok(result) => {
                    st.mark_source(pending.by_cloud());
                    result
                }
                Err(Halt::Rescued) => return None,
                Err(Cancelled) => {
                    hide(app);
                    return None;
                }
            }
        };
        let mut asr_ms = 0;
        match tail {
            Ok(Decoded::Piece(piece)) => {
                asr_ms = piece.ms;
                st.diag_rate = stopped.rate;
                st.commit_tail(piece, stopped.tail_lead > 0, stopped.total_audio_s);
            }
            Ok(Decoded::Empty) | Ok(Decoded::Deferred) => {}
            Err(error) => {
                match control.fall_back() {
                    Ok(true) => return None,
                    Ok(false) => {}
                    Err(_) => {
                        hide(app);
                        return None;
                    }
                }
                if !stopped.tail_16k.is_empty() {
                    typeless::allow_paste_for(st.id);
                    stopped.retry=Some(show(app,st.target,Capsule{state:CapsuleState::Error,text:"识别失败".into(),note:"retry".into(),..Default::default()}));
                    return None;
                }
                let message = tail_failure_message(&error, text::join_parts(&st.committed_aliased), copy_to_clipboard);
                let is_error = message.state == CapsuleState::Error;
                if is_error {
                    typeless::allow_paste_for(st.id);
                } else {
                    let partial = &message.text;
                    *app.state::<Arc<Shared>>().last.lock().unwrap() = partial.clone();
                    if st.cfg.keep_history && config::get().keep_history {
                        let meta = serde_json::json!({
                            "app_rev": env!("VALLEY_GIT_REV"),
                            "mode": st.cfg.mode,
                            "tail_error": error,
                            "partial": true,
                            "segments": st.diag_segs,
                            "terms_hit": st.committed_hits,
                        });
                        history::save(app.clone(), history::Dictation {
                            started: st.started,
                            ms: (stopped.total_audio_s * 1000.0).round() as i64,
                            mode: st.cfg.mode.as_str().into(),
                            raw: st.raw_parts.join(""),
                            draft: partial.clone(),
                            text: partial.clone(),
                            meta_json: meta.to_string(),
                        });
                    }
                }
                let g = show(app, st.target, message);
                if is_error {
                    hide_later(app, g, Duration::from_secs(12));
                }
                return None;
            }
        }
        let faithful = text::join_parts(&st.committed_aliased);
        if faithful.trim().is_empty() {
            typeless::allow_paste_for(st.id);
            let g = show(app, st.target, Capsule { state: CapsuleState::Error, text: "没有听到说话".into(), ..Default::default() });
            hide_later(app, g, Duration::from_millis(1500));
            return None;
        }
        Some((faithful, asr_ms))
    }

    /// 整理模式：整段加音近候选词和屏幕文字一次发给云端。没配 API 或请求失败时退回原话并提示。
    /// 忠实模式、按应用规则切到忠实、或处理中按过 Esc 用原文时原样返回。被取消返回 Err。
    fn polish(&self, st: &Recording, stopped: &Stopped, faithful: &str, control: &mut Finishing) -> Result<Polished, Halt> {
        let started = Instant::now();
        let target_app = if stopped.release_target != 0 {
            let name = win::exe_name(stopped.release_target);
            if name.is_empty() { st.focus_app.clone() } else { name }
        } else {
            st.focus_app.clone()
        };
        let style = if st.cfg.mode == Mode::Deep {
            st.cfg.style_for_app(&target_app)
        } else {
            polish::PolishStyle::Faithful
        };
        let mut out = Polished {
            text: faithful.to_owned(),
            toast: String::new(),
            guard_reasons: Vec::new(),
            usage: None,
            chunks: Vec::new(),
            candidates: Vec::new(),
            style,
            ms: 0,
        };
        if let Some(expansion) = dict::with(|d| d.snippet(&st.raw_parts.join(""))) {
            out.text=expansion;
            return Ok(out);
        }
        if !control.raw && !st.by_cloud && st.cfg.mode == Mode::Deep && style != polish::PolishStyle::Faithful {
            show(&self.app, st.target, Capsule { state: CapsuleState::Working, note: "整理中".into(), ..Default::default() });
            let (ptx, prx) = mpsc::bounded(1);
            let api = st.cfg.deep_api();
            // 屏幕文字一起发给 DeepSeek 纠错（2026-12-15 A/B 差别很大）。短句松键时后台可能还没读完，最多再等 400 ms。
            let until = Instant::now() + Duration::from_millis(400);
            while api.ready() && st.screen.get().is_none() && Instant::now() < until {
                std::thread::sleep(Duration::from_millis(20));
            }
            let ask = st.ask(faithful.to_owned(), style);
            let rolling = std::mem::take(&mut *st.rolling.lock().unwrap());
            std::thread::Builder::new()
                .name("polish-deep".into())
                .spawn(move || {
                    let _ = ptx.send(rolling.finish(&ask));
                })
                .ok();
            match control.wait(&prx, true)? {
                Some((res, usage)) => {
                    out.usage = usage;
                    out.text = res.text;
                    out.guard_reasons = res.guard_reasons;
                    for t in res.terms_candidates {
                        if !out.candidates.contains(&t) { out.candidates.push(t); }
                    }
                    if st.diag || st.cfg.keep_history { out.chunks = res.chunks; }
                    if res.used_fallback && !res.note.is_empty() { out.toast = res.note; }
                }
                None if control.raw => out.toast = "已用识别原文".into(),
                None if control.gave_up => {
                    out.toast = polish::TOO_SLOW.into();
                    if st.diag || st.cfg.keep_history { out.chunks.push(polish::ChunkTrace::gave_up(faithful)); }
                }
                None => {}
            }
        }
        out.ms = started.elapsed().as_millis();
        Ok(out)
    }

    /// 交付以后：写历史、诊断原音、延迟日志，不再碰胶囊。
    fn record(&self, st: Recording, mut stopped: Stopped, faithful: String, p: Polished, d: Delivered, cloud: Option<Rescued>) {
        let app = &self.app;
        let cfg = &st.cfg;
        let audio_s = (stopped.total_audio_s * 100.0).round() / 100.0;
        let gain_db = (st.max_gain_db * 10.0).round() / 10.0;


        // 诊断原音的重采样和写盘放到后台，历史记录先出现（最长 180 秒的音频要几十到上百毫秒）。
        let diag_job = (st.diag && config::get().keep_history).then(|| diag_dir(app)).flatten().map(|dir| {
            let audio = stopped.saved_audio.take().filter(|_| stopped.total_audio_s <= 180.0);
            let report = serde_json::json!({
                "session": st.id,
                "app_rev": env!("VALLEY_GIT_REV"),
                "mode": cfg.mode,
                "mic": st.mic_name,
                "focus_app": st.focus_app,
                "rate": stopped.rate,
                "audio_s": audio_s,
                "early_reused": false,
                "segments": st.diag_segs,
                "joined_aliased": faithful,
                "terms_hit": st.committed_hits,
                "terms_candidates": p.candidates,
                "polish_chunks": p.chunks,
                "final_text": p.text,
                "guard": p.guard_reasons,
            });
            (dir, audio, std::mem::take(&mut stopped.prefix), report)
        });

        let delivered_app = if d.delivered_hwnd != 0 {
            let name = win::exe_name(d.delivered_hwnd);
            if name.is_empty() { st.focus_app.clone() } else { name }
        } else {
            st.focus_app.clone()
        };
        let switched_from = (d.delivered_hwnd != 0 && d.delivered_hwnd != st.target).then(|| st.focus_app.clone());

        if cfg.keep_history && config::get().keep_history {
            let prompt_ver = if cfg.mode == Mode::Deep { polish::DEEP_PROMPT_VER } else { "faithful-v1" };
            let mut meta = serde_json::json!({
                "app_rev": env!("VALLEY_GIT_REV"),
                "app_built": env!("VALLEY_BUILD_UNIX"),
                "prompt_ver": prompt_ver,
                "mode": cfg.mode,
                "polish_style": p.style.as_str(),
                "mic": st.mic_name,
                "focus_app": delivered_app,
                "audio_s": audio_s,
                "asr_ms": d.asr_ms,
                "polish_ms": p.ms,
                "total_ms": d.released.elapsed().as_millis(),
                "gain_db": gain_db,
                "early_reused": false,
                "esc_raw": d.esc_raw,
                "segments": st.diag_segs,
                "terms_hit": st.committed_hits,
                "terms_candidates": p.candidates,
                "screen_chars": st.screen.get().map(|s| s.chars),
                "screen_ms": st.screen.get().map(|s| s.ms),
                "screen_reads": st.screen.get().map(|s| s.reads),
                "polish_chunks": p.chunks,
                "guard_reasons": p.guard_reasons,
                "deep_usage": p.usage,
            });
            if let Some(c) = &cloud {
                meta["asr_backend"] = cloud_asr::BACKEND.into();
                meta["cloud"] = serde_json::json!({ "why": c.why, "ms": c.ms, "after_ms": c.after_ms });
            } else if st.by_cloud {
                meta["asr_backend"] = cloud_asr::BACKEND.into();
                meta["cloud"] = serde_json::json!({ "why": "manual", "ms": d.asr_ms, "after_ms": 0 });
            }
            if let Some(from) = switched_from {
                meta["switched_from"] = serde_json::json!(from);
            }
            history::save(app.clone(), history::Dictation {
                started: st.started,
                ms: (stopped.total_audio_s * 1000.0).round() as i64,
                mode: cfg.mode.as_str().into(),
                raw: st.raw_parts.join(""),
                draft: faithful,
                text: p.text.clone(),
                meta_json: meta.to_string(),
            });
        }
        if let Some((dir, audio, mut prefix, report)) = diag_job {
            let rate = stopped.rate;
            let _ = std::thread::Builder::new().name("diag-write".into()).spawn(move || {
                let _ = std::fs::create_dir_all(&dir);
                if let Some(raw) = audio {
                    prefix.extend(audio::resample(&raw, rate));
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
                "segments": st.committed_aliased.len(),
                "recovered_tail": st.defer_tail,
                "audio_s": audio_s,
                "mic_open_ms": st.mic_open_ms,
                "early_reused": false,
                "capture_ms": stopped.capture_ms,
                "segment_wait_ms": stopped.segment_wait_ms,
                "stop_ms": stopped.stop_ms,
                "asr_ms": d.asr_ms,
                "polish_ms": p.ms,
                "deliver_ms": d.t_deliver.elapsed().as_millis(),
                "total_ms": d.released.elapsed().as_millis(),
                "chars": p.text.chars().count(),
                "gain_db": gain_db,
                "mode": cfg.mode,
                "mic": st.mic_name,
                "focus": d.focus,
                "how": d.how,
                "guard": p.guard_reasons,
                "cloud": cloud.as_ref().map(|c| c.why).or(st.by_cloud.then_some("manual")),
            }),
        );
    }
}

fn send_ev(app: &AppHandle, ev: Ev) {
    let _ = app.state::<Arc<Shared>>().ev_tx.send(ev);
}

// ------------------------------------------------------------------ Tauri 命令

#[derive(Serialize)]
struct AppInfo {
    version: &'static str,
    rev: &'static str,
    diag: bool,
    typeless_installed: bool,
}

#[tauri::command]
fn get_app_info(app: AppHandle) -> AppInfo {
    AppInfo {
        version: env!("CARGO_PKG_VERSION"),
        rev: env!("VALLEY_GIT_REV"),
        diag: diag_dir(&app).is_some(),
        typeless_installed: typeless::installed(),
    }
}

#[tauri::command]
fn set_diagnostic(app: AppHandle, enabled: bool) -> Result<bool, String> {
    let dir = app.path().app_log_dir().map_err(|e| format!("无法定位日志目录：{e}"))?;
    std::fs::create_dir_all(&dir).map_err(|e| format!("无法创建日志目录：{e}"))?;
    let flag = dir.join("diag.on");
    if enabled {
        if !flag.exists() {
            std::fs::write(&flag, b"").map_err(|e| format!("开启诊断失败：{e}"))?;
        }
    } else {
        for name in ["diag.on", "diag-last.wav", "diag-last.json"] {
            match std::fs::remove_file(dir.join(name)) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(format!("关闭诊断失败：{e}")),
            }
        }
    }
    Ok(diag_dir(&app).is_some())
}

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
        if cfg.talk_keys != previous.talk_keys || cfg.paste_keys != previous.paste_keys
            || cfg.keep_history != previous.keep_history || cfg.typeless != previous.typeless
            || cfg.typeless_mode() != previous.typeless_mode() {
            apply_bindings(&cfg);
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
async fn test_cloud_asr(key: String) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || CloudAsr { key, ..Default::default() }.probe().map(|ms| format!("连通正常（{ms} ms）")))
        .await
        .map_err(|e| format!("测试任务异常：{e}"))?
}

#[tauri::command]
async fn test_polish_api(base: String, key: String, model: String) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || polish::test_api(&base, &key, &model))
        .await
        .map_err(|e| format!("测试任务异常：{e}"))?
}

#[tauri::command]
fn get_words() -> Result<dict::WordsFile, String> {
    dict::get_words()
}

#[tauri::command]
fn save_word(
    app: AppHandle,
    canonical: String,
    aliases: Vec<String>,
    state: Option<dict::WordState>,
    prev_id: Option<String>,
) -> Result<dict::WordsFile, String> {
    let words = dict::save_word(
        &canonical,
        aliases,
        state.unwrap_or(dict::WordState::Active),
        prev_id.as_deref(),
    )?;
    let _ = app.emit("words-updated", words.clone());
    Ok(words)
}

#[tauri::command]
fn set_word_state(
    app: AppHandle,
    id: String,
    state: dict::WordState,
) -> Result<dict::WordsFile, String> {
    let words = dict::set_word_state(&id, state)?;
    let _ = app.emit("words-updated", words.clone());
    Ok(words)
}

#[tauri::command]
fn delete_word(app: AppHandle, id: String) -> Result<dict::WordsFile, String> {
    let words = dict::delete_word(&id)?;
    let _ = app.emit("words-updated", words.clone());
    Ok(words)
}

#[tauri::command]
fn accept_suggestion(app: AppHandle, wrong: String, right: String) -> Result<dict::WordsFile, String> {
    let words = dict::accept_suggestion(&wrong, &right)?;
    let _ = app.emit("words-updated", words.clone());
    Ok(words)
}

#[tauri::command]
fn save_snippet(
    app: AppHandle,
    id: Option<String>,
    triggers: Vec<String>,
    expansion: String,
) -> Result<dict::WordsFile, String> {
    let words = dict::save_snippet(id.as_deref(), triggers, expansion)?;
    let _ = app.emit("words-updated", words.clone());
    Ok(words)
}

#[tauri::command]
fn save_context_group(
    app: AppHandle,
    id: Option<String>,
    triggers: Vec<String>,
    terms: Vec<String>,
) -> Result<dict::WordsFile, String> {
    let words = dict::save_context_group(id.as_deref(), triggers, terms)?;
    let _ = app.emit("words-updated", words.clone());
    Ok(words)
}

#[tauri::command]
fn delete_context_group(app: AppHandle, id: String) -> Result<dict::WordsFile, String> {
    let words = dict::delete_context_group(&id)?;
    let _ = app.emit("words-updated", words.clone());
    Ok(words)
}

#[tauri::command]
fn capsule_copy(app: AppHandle, id: u64, text: String) -> bool {
    // 复制用户看到的这一张卡片，避免刚展示时读到上一段听写。
    if id == 0 || id != OVERLAY.generation() || id != OVERLAY.panel() || text.is_empty() {
        return false;
    }
    let copied = copy_to_clipboard(&text);
    if copied { send_ev(&app, Ev::Hide(id)); }
    copied
}

#[tauri::command]
fn capsule_retry(app:AppHandle,id:u64) {send_ev(&app,Ev::Retry(id));}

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
    if window.label() != "capsule" || id == 0 || OVERLAY.panel() != id { return; }
    if let Ok(hwnd) = window.hwnd() {
        let (w,h) = panel_size(expanded);
        win::show_capsule(hwnd.0 as isize, 0, w, h, window.scale_factor().unwrap_or(1.), win::Placement::Resize);
    }
}

#[tauri::command]
fn overlay_move(window: tauri::WebviewWindow, id: u64, dx: f64, dy: f64, expanded: bool) {
    if window.label() != "capsule" || id == 0 { return; }
    let (w, h) = if OVERLAY.panel() == id {
        panel_size(expanded)
    } else if OVERLAY.drag() == id {
        // 拖动时保留 Typeless 跟录小圆点宽度，避免窗口从 316px 被收窄到 240px 把左侧圆点裁掉。
        capsule_window_size_for(typeless::hiding() || typeless::bar_active())
    } else if OVERLAY.orb() == id {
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
        .plugin(tauri_plugin_single_instance::init(|app, args, _| {
            if args.get(1).is_some_and(|v| v == "--pair-phone") {
                let _ = lan::export_pair(app);
            } else {
                open_settings(app);
            }
        }))
        .invoke_handler(tauri::generate_handler![
            history::history_page,
            history::history_insights,
            history::history_latency,
            history::history_agent_brief,
            history::history_audio,
            history::history_download,
            history::history_delete,
            history::history_sync,
            clipboard::clip_list,
            clipboard::clip_image,
            clipboard::clip_copy,
            clipboard::clip_pin,
            clipboard::clip_delete,
            clipboard::clip_clear,
            phone::phone_linked,
            phone::phone_batches,
            phone::phone_file,
            phone::phone_copy,
            phone::phone_open,
            phone::phone_delete,
            phone::phone_send,
            phone::pick_folder,
            phone::photo_list,
            phone::photo_thumb,
            phone::photo_copy,
            phone::photo_save,
            minutes::minutes_list,
            minutes::minutes_get,
            minutes::minutes_audio,
            minutes::minutes_record,
            minutes::minutes_level,
            minutes::minutes_pause,
            minutes::minutes_stop,
            minutes::minutes_import,
            minutes::minutes_rename,
            minutes::minutes_delete,
            minutes::minutes_write,
            minutes::minutes_rehear,
            minutes::minutes_review,
            lan::lan_status,
            lan::lan_pair,
            lan::lan_cancel,
            lan::lan_forget,
            get_app_info,
            set_diagnostic,
            get_config,
            set_config,
            capture_hotkey,
            cancel_capture,
            test_polish_api,
            test_cloud_asr,
            models::model_status,
            models::download_model,
            models::cancel_model_download,
            models::install_engine,
            get_words,
            save_word,
            set_word_state,
            delete_word,
            accept_suggestion,
            undo_learned,
            save_snippet,
            save_context_group,
            delete_context_group,
            capsule_copy,
            capsule_retry,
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
            if let Ok(local) = app.path().app_local_data_dir() { models::init(local); }
            config::init(data_dir);
            if let Err(e) = config::ensure_identity() {
                eprintln!("{e}");
            }
            if let Err(e) = dict::prepare_files() {
                eprintln!("{e}");
            }
            dict::init();
            let cfg = config::get();
            history::start(handle.clone());
            lan::start(handle.clone());
            clipboard::start(handle.clone());
            phone::start(handle.clone());
            minutes::start(handle.clone());
            if std::env::args_os().nth(1).is_some_and(|v| v == "--pair-phone") {
                let _ = lan::export_pair(&handle);
            }
            apply_bindings(&cfg);
            win::set_mouse(cfg.shake_ball);
            win::set_autostart(cfg.autostart);

            let (tx, rx) = mpsc::unbounded();
            let shared = Arc::new(Shared {
                last: Mutex::new(String::new()),
                ev_tx: tx.clone(),
            });
            app.manage(shared);
            let bar_app = handle.clone();
            typeless::on_bar(move |on| { let _ = bar_app.emit_to("capsule", "typeless", on); });
            let paste_app = handle.clone();
            typeless::on_paste_latency(move |started, ms| { history::record_typeless_paste_ms(&paste_app, started, ms); });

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
    fn tail_failure_preserves_text_and_reports_actual_copy_status() {
        let empty = tail_failure_message("超时", String::new(), |_| panic!("nothing to copy"));
        assert_eq!(empty.state, CapsuleState::Error);
        assert_eq!(empty.note, "no-copy");
        for copied in [false, true] {
            let message = tail_failure_message("超时", "前半段".into(), |text| {
                assert_eq!(text, "前半段");
                copied
            });
            assert_eq!(message.state, CapsuleState::Card);
            assert_eq!(message.text, "前半段");
            assert_eq!(message.note.contains("已复制"), copied);
            assert_eq!(message.note.contains("复制失败"), !copied);
        }
    }

    #[test]
    fn undo_toast_note_recognizes_both_v1_and_v2_receipts() {
        assert!(is_undo_note("undo\u{1f}错\u{1f}对"));
        assert!(is_undo_note("undo2\u{1f}[{\"word_id\":\"a\"}]"));
        assert!(!is_undo_note(""));
        assert!(!is_undo_note("retry"));
    }

    #[test]
    fn toggle_mode_ignores_immediate_double_trigger_bounce() {
        let opened = Instant::now();
        assert!(is_toggle_bounce(opened, opened));
        assert!(is_toggle_bounce(opened, opened + Duration::from_millis(125)));
        assert!(is_toggle_bounce(opened, opened + Duration::from_millis(279)));
        assert!(!is_toggle_bounce(opened, opened + Duration::from_millis(280)));
    }

    #[test]
    fn keyboard_capsule_clears_the_toolbar() {
        assert_eq!(CAPSULE_SIZE, (240., 40.));
        assert_eq!(capsule_window_size_for(false), CAPSULE_SIZE);
        assert_eq!(capsule_window_size_for(true), CAPSULE_SIZE_TYPELESS);
        // 按录像 3840×2160、250% 缩放估算，工具栏中心距底约 148 物理像素。
        assert!((CAPSULE_SIZE.1 + 2.) * 2.5 < 148. - 30.);
    }

    #[test]
    fn working_capsule_stays_where_it_is() {
        let working = Capsule { state: CapsuleState::Working, ..Default::default() };
        assert_eq!(placement(&working, 0, 8), (win::Placement::Stay, 0));
    }

    #[test]
    fn release_target_follows_mid_recording_switch_but_blocks_post_release_switch() {
        let overlay = 999isize;
        // 录音中途从窗口 A(100) 切到窗口 B(200)，松键时锁定 B(200)。
        let locked = resolve_release_target(100, 200, overlay, false);
        assert_eq!(locked, 200);
        // 整理完仍在 B(200) → 放行直写。
        assert_eq!(check_delivery_target(locked, 200, overlay), TargetCheck::Ready(200));
        // 整理期间用户切到微信 C(300) → 禁止错窗粘贴。
        assert_eq!(check_delivery_target(locked, 300, overlay), TargetCheck::Switched { current_fg: 300 });
        // 胶囊浮层本身不触发切窗误判。
        assert_eq!(resolve_release_target(100, overlay, overlay, false), 100);
        assert_eq!(check_delivery_target(locked, overlay, overlay), TargetCheck::Ready(200));
        // 悬浮球录音始终锁定唤出时的原窗口。
        assert_eq!(resolve_release_target(100, 200, overlay, true), 100);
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
        let mut control = Finishing::new(&events, true);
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

    #[test]
    fn cloud_takes_over_when_local_is_slow_or_broken() {
        let (ok, seen) = cloud_asr::fake_server(200, r#"{"text":"嗯，云端认的"}"#, Duration::ZERO);
        let (bad, _) = cloud_asr::fake_server(500, "{}", Duration::ZERO);
        let (tx, events) = mpsc::unbounded();
        let (model, reply) = mpsc::unbounded::<&str>();
        let arm = |url: &str| {
            let rest = (0..32000).map(|i| (i as f32 * 0.09).sin() * 0.2).collect();
            let cloud = CloudAsr { key: "k".into(), after_ms: 50, url: Some(url.into()), ..Default::default() };
            let take = Arc::new(Take { prefix: Vec::new(), rest, rate: 16000 });
            let mut c = Finishing::new(&events, true);
            c.rescue = Some(Rescue::new(cloud, take, Instant::now(), 2.0, None));
            c
        };
        // 本地一直没回来：云端接手，只换词典词，不经过整理。
        let mut c = arm(&ok);
        assert!(matches!(c.wait(&reply, false), Err(Halt::Rescued)));
        let got = c.rescued.take().unwrap();
        assert_eq!(got.why, "slow");
        let mut st = empty_recording();
        st.committed_aliased.push("本地认到一半".into());
        let (faithful, _, p) = st.adopt(&got, 2.0);
        assert_eq!((faithful.as_str(), p.text.as_str()), ("嗯，云端认的", "嗯，云端认的"));
        // 本地报错时立刻换云端；云端也失败就照旧报本地的错。
        assert!(arm(&ok).fall_back().unwrap());
        assert!(!arm(&bad).fall_back().unwrap());
        // 云端失败不影响继续等本地。
        let mut c = arm(&bad);
        let late = model.clone();
        std::thread::spawn(move || { std::thread::sleep(Duration::from_millis(400)); let _ = late.send("本地"); });
        assert_eq!(c.wait(&reply, false).unwrap(), Some("本地"));
        // 已经认出来、只是整理没回来：不发录音，多等一会儿就放弃整理；期间回来了照常用。
        let before = seen.lock().unwrap().len();
        let mut c = arm(&ok);
        assert_eq!(c.wait(&reply, true).unwrap(), None);
        assert!(c.gave_up && !c.raw);
        let mut c = arm(&ok);
        c.rescue.as_mut().unwrap().grace = Some(Duration::from_secs(5));
        let late = model.clone();
        std::thread::spawn(move || { std::thread::sleep(Duration::from_millis(200)); let _ = late.send("整理好"); });
        assert_eq!(c.wait(&reply, true).unwrap(), Some("整理好"));
        assert!(!c.gave_up);
        // 本地够快就不联网，取消也不联网。
        model.send("本地").unwrap();
        assert_eq!(arm(&ok).wait(&reply, false).unwrap(), Some("本地"));
        tx.send(Ev::CapsuleCancel).unwrap();
        assert!(matches!(arm(&ok).wait(&reply, false), Err(Cancelled)));
        assert_eq!(seen.lock().unwrap().len(), before);
    }

    fn empty_recording() -> Recording {
        Recording::new(config::Config::default(), 0, Instant::now())
    }

    #[test]
    fn overlapped_segment_advances_by_new_samples_and_drops_repeated_words() {
        let mut st = empty_recording();
        st.commit_segment(Ok(Decoded::Piece(Piece { text: "我们要用最快的思".into(), ms: 1, gain_db: 0. })), 30_000);
        assert_eq!(st.seg_start, 30_000);
        st.lead = 1_200;
        st.commit_segment(Ok(Decoded::Piece(Piece { text: "最快的思维，去说出来。".into(), ms: 1, gain_db: 0. })), 20_000);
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
        st.commit_segment(Ok(Decoded::Piece(Piece { text: "第一句".into(), ms: 10, gain_db: 3. })), 1000);
        st.commit_segment(Ok(Decoded::Empty), 300);
        assert_eq!(st.seg_start, 1300);
        // 中途切段遇到「疑似轻声但引擎空输出」仍不推进游标，留到尾段再试。
        st.commit_segment(Ok(Decoded::Deferred), 400);
        assert!(st.defer_tail);
        assert_eq!(st.seg_start, 1300);
        st.defer_tail = false;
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
        // 引擎健康返回空串：停麦尾段一律当无人声（Ok(None)），绝不伪装成引擎报错。
        assert!(decode_piece(&pcm, |_| Ok((" ".into(), 0))).unwrap().is_none());
        assert!(decode_piece(&[0.0; 3200], |_| panic!("silence")).unwrap().is_none());
        assert_eq!(text::join_parts(&["使用 Claude".into(), "Code".into(), "检查".into()]), "使用 Claude Code检查");
    }

    #[test]
    fn quiet_tail_after_committed_speech_is_empty_not_an_error() {
        // 前段已提交 + 尾段 2 秒只有 -38dB 按键脉冲、识别器返回空串：不报错，前面文字可继续整理交付。
        let mut st = empty_recording();
        st.committed_aliased.push("我感觉山谷桌面端体验很好。".into());
        let mut pcm = vec![0f32; 32000];
        for (i, s) in pcm.iter_mut().enumerate().skip(16000).take(1600) {
            *s = (i as f32 * 0.3).sin() * 0.02;
        }
        let tail = decode_piece(&pcm, |_| Ok((String::new(), 120)));
        assert!(tail.is_ok(), "{tail:?}");
        assert!(tail.unwrap().is_none());
        let faithful = text::join_parts(&st.committed_aliased);
        assert_eq!(faithful, "我感觉山谷桌面端体验很好。");
        // 中途实时切段遇到同样波形仍返回 Deferred，保留尾段重试保护。
        let live = valley_text::speech::decode_piece_mode(&pcm, true, |_| Ok((String::new(), 120))).unwrap();
        assert!(matches!(live, Decoded::Deferred), "{live:?}");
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
        // 仅回放测试可开 Top-30 词表偏置（VALLEY_GOLDEN_VOCAB=1）：只在模型支持 vocabulary 时生效，带回声护栏。
        if std::env::var("VALLEY_GOLDEN_VOCAB").as_deref() == Ok("1") {
            if let Some(dir) = std::env::var_os("VALLEY_GOLDEN_DICT") {
                let path = std::path::PathBuf::from(dir).join("words.json");
                let words = std::fs::read_to_string(path)
                    .ok()
                    .and_then(|s| serde_json::from_str::<valley_text::dict::WordsFile>(&s).ok())
                    .map(|f| valley_text::vocab_bias::top_terms(&f.words, 30))
                    .unwrap_or_default();
                std::env::set_var("VALLEY_ASR_VOCAB", serde_json::to_string(&words).unwrap_or_default());
            }
        } else {
            std::env::remove_var("VALLEY_ASR_VOCAB");
        }
        let mut engine = engine::Engine::spawn().unwrap();
        engine.wait_ready(Duration::from_secs(120)).unwrap();
        // 仅回放测试可开双风格对照或自定义切段参数（VALLEY_GOLDEN_CUTS="12,16,20"，单位秒）。
        let compare = std::env::var("VALLEY_REPLAY_COMPARE_STYLES").as_deref() == Ok("1");
        let cuts = match std::env::var("VALLEY_GOLDEN_CUTS") {
            Ok(s) if !s.trim().is_empty() => {
                let nums: Vec<usize> = s.split(',').map(|p| p.trim().parse().expect("VALLEY_GOLDEN_CUTS 须为 seg,soft,hard 秒")).collect();
                assert_eq!(nums.len(), 3, "VALLEY_GOLDEN_CUTS 须为三段秒数，如 12,16,20");
                valley_text::speech::Cuts::from_secs(nums[0], nums[1], nums[2])
            }
            _ => valley_text::speech::Cuts::DESKTOP,
        };
        let mut lines = Vec::new();
        let list = std::fs::read_to_string(list).unwrap();
        let jobs = list.lines().map(str::trim).filter(|l| !l.is_empty()).enumerate().flat_map(|(i, wav)| {
            let mut styles = [Style::Clean, Style::Verbatim];
            if i % 2 == 1 { styles.reverse(); }
            if !compare { styles[0] = ASR_STYLE; }
            styles.into_iter().take(if compare { 2 } else { 1 }).map(move |style| (wav, style))
        });
        for (wav, style) in jobs {
            let pcm = wav_pcm16k(wav);
            let mut st = empty_recording();
            let mut cap = audio::ReplayCapture::with_cuts(cuts);
            let mut error = None;
            // 每段识别原文和「开头是否带着上一段末尾」，评测把它交给 `valley.exe --pipeline` 重放文字处理。
            let mut pieces: Vec<serde_json::Value> = Vec::new();
            let mut asr_ms = 0u64;
            for chunk in pcm.chunks(3200) {
                cap.push(chunk);
                if let audio::Cut::Audio { samples, lead, .. } = cap.take_segment(st.seg_start) {
                    st.lead = lead;
                    let request = [st.id, st.seg_start as u64];
                    let result = valley_text::speech::decode_piece_mode(&samples, true, |p| engine.transcribe(p, style, request));
                    if let Ok(Decoded::Piece(p)) = &result {
                        pieces.push(serde_json::json!([p.text, lead > 0]));
                        asr_ms += p.ms;
                    }
                    st.commit_segment(result, samples.len());
                }
            }
            let (all_raw, base) = cap.stop();
            let (from, tail_lead) = st.tail_start(base, all_raw.len(), 16000);
            let tail_audio_ms = (all_raw.len().saturating_sub(from) as u64) * 1000 / 16000;
            let request = [st.id, st.seg_start as u64];
            let mut tail_ms = 0;
            match decode_piece(&all_raw[from..], |p| engine.transcribe(p, style, request)) {
                Ok(Some(piece)) => {
                    pieces.push(serde_json::json!([piece.text, tail_lead > 0]));
                    tail_ms = piece.ms;
                    asr_ms += piece.ms;
                    st.commit_tail(piece, tail_lead > 0, 0.0);
                }
                Ok(None) => {}
                Err(e) => error = Some(e),
            }
            let parts = &st.committed_aliased;
            let faithful = text::join_parts(parts);
            let terms = dict::with(|d| pipeline::terms(d, &faithful));
            let mut row = serde_json::json!({
                "wav": wav,
                "segments": parts.len(),
                "defer_tail": st.defer_tail,
                "error": error,
                "raw": st.raw_parts.join(""),
                "faithful": faithful,
                "terms": terms,
                "pieces": pieces,
                "asr_ms": asr_ms,
                "tail_audio_ms": tail_audio_ms,
            });
            if compare {
                row["style"] = serde_json::json!(match style {
                    Style::Clean => "clean",
                    Style::Verbatim => "verbatim",
                });
                row["tail_ms"] = serde_json::json!(tail_ms);
                println!("{} {style:?} {asr_ms}ms", lines.len() + 1);
            } else {
                println!("{wav}: {} 段 {faithful}", parts.len());
            }
            lines.push(row.to_string());
        }
        drop(engine);
        std::fs::write(out_path, lines.join("\n") + "\n").unwrap();
    }
}
