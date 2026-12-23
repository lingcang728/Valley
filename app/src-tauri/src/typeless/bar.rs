//! Typeless 的录音条与真实录麦状态监测：
//! - 窗口探测：Typeless 干活时把标题为 `Status` 的透明窗口（`Chrome_WidgetWin_1`，进程 `Typeless.exe`）
//!   从左上角空闲小框撑成屏幕下方的一大块。
//! - 真实录麦状态（WASAPI `IAudioSessionManager2`）：区分「正在录麦（`AudioSessionStateActive`）」与
//!   「正在上传整理 / 显示结果卡（无活跃捕获会话）」，彻底消除固定 30 秒超时与盲按补停。

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use windows::core::{w, Interface};
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Media::Audio::{
    eCapture, AudioSessionStateActive, IAudioSessionControl2, IAudioSessionManager2,
    IMMDeviceEnumerator, MMDeviceEnumerator, DEVICE_STATE_ACTIVE,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CLSCTX_ALL, COINIT_MULTITHREADED,
};
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowExW, GetWindowRect, IsWindow, IsWindowVisible, ShowWindowAsync, SW_HIDE,
    SW_SHOWNOACTIVATE,
};

use super::EndedBy;
use crate::win;

/// 空闲时是几十像素的小框，干活时是几百上千像素的一大块。
const BUSY_PX: i32 = 200;
/// 藏得慢了它的条会闪一下。
const POLL: Duration = Duration::from_millis(20);
/// WASAPI 捕获会话采样间隔（仅在录音结束后的短观察期内调用，零常驻开销）。
const MIC_POLL_MS: u64 = 220;
/// 点 ×/Esc/✓ 结束时，Typeless 没收到说话键，短等 180ms 确认后即判需补停。
const SETTLE_UI_MS: u64 = 180;
/// 按共用说话键结束时，等 600ms 给 Typeless 正常收麦；之后仍握麦即判定漏停或相位反转。
const SETTLE_KEY_MS: u64 = 600;
/// 补按一次说话键后，再等 1500ms 仍未放麦则立刻撤回隐藏，让用户一眼看到异常。
const POST_TAP_REVEAL_MS: u64 = 1500;
/// 正常结束但 Typeless 已回到空闲小框，满 1200ms 即可退出观察并恢复窗口。
const IDLE_CONFIRM_MS: u64 = 1200;
/// WASAPI 不可用时的保守异常提前显形上限（绝不盲按补停，也不闷藏 35 秒）。
const FALLBACK_UNKNOWN_MIC_BASE_MS: u64 = 12_000;
const FALLBACK_UNKNOWN_MIC_MAX_EXTRA_MS: u64 = 15_000;
/// 确认已放麦（正在云端整理）时允许隐藏的最大兜底上限。
const PROCESSING_CAP_MIN_MS: u64 = 45_000;
const PROCESSING_CAP_MAX_MS: u64 = 120_000;

static WATCHING: AtomicBool = AtomicBool::new(false);
/// 藏着的这段时间 Typeless 在录或在整理：胶囊左边的小球跟着它。
static ACTIVE: AtomicBool = AtomicBool::new(false);
/// 最近一次观测到 Typeless `Status` 窗口处于撑开状态的时间（`win::now_ms`）。
static LAST_BUSY_MS: AtomicU64 = AtomicU64::new(0);
static SINK: OnceLock<Box<dyn Fn(bool) + Send + Sync>> = OnceLock::new();
static PASTE_SINK: OnceLock<Box<dyn Fn(i64, u64) + Send + Sync>> = OnceLock::new();
static STATE: Mutex<WatchMachine> = Mutex::new(WatchMachine::new());

pub fn on_change(f: impl Fn(bool) + Send + Sync + 'static) {
    let _ = SINK.set(Box::new(f));
}

pub fn on_paste_latency(f: impl Fn(i64, u64) + Send + Sync + 'static) {
    let _ = PASTE_SINK.set(Box::new(f));
}

pub fn active() -> bool {
    ACTIVE.load(Ordering::Acquire)
}

/// Typeless 当前或近 10 秒内曾处于撑开忙碌态（给无 tag 兜底粘贴拦截用）。
pub(super) fn active_or_recent(now: u64) -> bool {
    if active() {
        return true;
    }
    let last = LAST_BUSY_MS.load(Ordering::Acquire);
    last != 0 && now.saturating_sub(last) <= 10_000
}

fn set_active(on: bool) {
    if ACTIVE.swap(on, Ordering::AcqRel) != on {
        if let Some(f) = SINK.get() {
            f(on);
        }
    }
}

pub(super) fn find() -> Option<isize> {
    let mut after = None;
    loop {
        let h = unsafe { FindWindowExW(None, after, w!("Chrome_WidgetWin_1"), w!("Status")) }.ok()?;
        if h.is_invalid() {
            return None;
        }
        if win::exe_name(h.0 as isize).eq_ignore_ascii_case("Typeless.exe") {
            return Some(h.0 as isize);
        }
        after = Some(h);
    }
}

/// (看得见, 撑开着)。窗口没了返回 None。
fn probe(hwnd: isize) -> Option<(bool, bool)> {
    let h = HWND(hwnd as _);
    unsafe {
        if !IsWindow(Some(h)).as_bool() {
            return None;
        }
        let mut r = RECT::default();
        GetWindowRect(h, &mut r).ok()?;
        Some((
            IsWindowVisible(h).as_bool(),
            r.right - r.left >= BUSY_PX || r.bottom - r.top >= BUSY_PX,
        ))
    }
}

/// 通过 Windows WASAPI `IAudioSessionManager2` 实查 `Typeless.exe` 当前是否持有活跃麦克风捕获会话。
/// - `Some(true)`：确认 Typeless 正在录麦；
/// - `Some(false)`：确认 Typeless 未录麦（空闲、上传整理或显示结果）；
/// - `None`：COM / WASAPI 查询失败，调用方必须保守处理（绝不盲按热键）。
pub(super) fn mic_active() -> Option<bool> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let enumerator: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).ok()?;
        let collection = enumerator
            .EnumAudioEndpoints(eCapture, DEVICE_STATE_ACTIVE)
            .ok()?;
        let dev_count = collection.GetCount().ok()?;
        for d in 0..dev_count {
            let Ok(dev) = collection.Item(d) else {
                continue;
            };
            let Ok(mgr) = dev.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None) else {
                continue;
            };
            let Ok(sessions) = mgr.GetSessionEnumerator() else {
                continue;
            };
            let count = sessions.GetCount().unwrap_or(0);
            for i in 0..count {
                let Ok(ctrl) = sessions.GetSession(i) else {
                    continue;
                };
                if ctrl.GetState().ok() != Some(AudioSessionStateActive) {
                    continue;
                }
                let Ok(ctrl2) = ctrl.cast::<IAudioSessionControl2>() else {
                    continue;
                };
                let Ok(pid) = ctrl2.GetProcessId() else {
                    continue;
                };
                if pid != 0 && win::exe_name_by_pid(pid).eq_ignore_ascii_case("Typeless.exe") {
                    return Some(true);
                }
            }
        }
        Some(false)
    }
}

/// 上次山谷没来得及还原就退出了（被杀、被替换）：它空闲时的小框本来是显示着的。
pub(super) fn restore() {
    if let Some(h) = find() {
        if probe(h).is_some_and(|(visible, busy)| !visible && !busy) {
            unsafe {
                let _ = ShowWindowAsync(HWND(h as _), SW_SHOWNOACTIVATE);
            }
        }
    }
}

// ------------------------------------------------------------------ 纯状态机（无 Windows 依赖，可完整单测）

#[derive(Debug, Clone, PartialEq, Eq)]
enum Phase {
    Idle,
    Recording {
        session_id: u64,
    },
    PostStop {
        session_id: u64,
        ended_at: u64,
        ended_by: EndedBy,
        toggle: bool,
        talk_keys: Vec<u32>,
        audio_ms: u64,
        stop_attempted: bool,
        stop_tapped_at: Option<u64>,
        paste_seen: bool,
        fallback_allowed: bool,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum StepAction {
    /// 继续隐藏（若条撑开则保持隐藏）。
    KeepHiding,
    /// 确认 Typeless 在录麦，允许补按一次说话键让它停下。
    TapStop { session_id: u64, talk_keys: Vec<u32> },
    /// 正常结束或异常超时：立刻恢复显示并退出观察循环。
    ReleaseAndStop,
}

#[derive(Debug)]
struct WatchMachine {
    phase: Phase,
}

impl WatchMachine {
    const fn new() -> Self {
        Self { phase: Phase::Idle }
    }

    fn on_start(&mut self, session_id: u64) {
        self.phase = Phase::Recording { session_id };
    }

    fn on_end(
        &mut self,
        session_id: u64,
        now: u64,
        ended_by: EndedBy,
        toggle: bool,
        talk_keys: Vec<u32>,
        audio_ms: u64,
    ) {
        self.phase = Phase::PostStop {
            session_id,
            ended_at: now,
            ended_by,
            toggle,
            talk_keys,
            audio_ms,
            stop_attempted: false,
            stop_tapped_at: None,
            paste_seen: false,
            fallback_allowed: false,
        };
    }

    fn on_paste_swallowed(&mut self) {
        if let Phase::PostStop { paste_seen, .. } = &mut self.phase {
            *paste_seen = true;
        }
    }

    fn on_allow_paste(&mut self, session_id: u64) {
        if let Phase::PostStop {
            session_id: sid,
            fallback_allowed,
            ..
        } = &mut self.phase
        {
            if *sid == session_id {
                *fallback_allowed = true;
            }
        }
    }

    fn on_stop(&mut self) {
        self.phase = Phase::Idle;
    }

    fn needs_mic_probe(&self) -> bool {
        matches!(self.phase, Phase::PostStop { .. })
    }

    fn is_idle(&self) -> bool {
        matches!(self.phase, Phase::Idle)
    }

    fn step(&mut self, now: u64, busy: bool, mic: Option<bool>, keys_idle: bool) -> StepAction {
        match &mut self.phase {
            Phase::Idle => StepAction::ReleaseAndStop,
            Phase::Recording { .. } => StepAction::KeepHiding,
            Phase::PostStop {
                session_id,
                ended_at,
                ended_by,
                toggle,
                talk_keys,
                audio_ms,
                stop_attempted,
                stop_tapped_at,
                paste_seen,
                fallback_allowed,
            } => {
                let elapsed = now.saturating_sub(*ended_at);

                // 1. 已经吞到它的晚到粘贴，且条已缩回空闲小框 → 立刻收工还原，不等死超时。
                if *paste_seen && !busy && mic != Some(true) {
                    self.phase = Phase::Idle;
                    return StepAction::ReleaseAndStop;
                }

                // 2. 山谷未出字已放行兜底粘贴：等它回到空闲且不录麦，或超过处理上限即放手。
                if *fallback_allowed && !busy && mic != Some(true) && elapsed >= IDLE_CONFIRM_MS {
                    self.phase = Phase::Idle;
                    return StepAction::ReleaseAndStop;
                }

                // 3. WASAPI 实证 Typeless 仍在录麦（覆盖：点 ×/Esc/✓、漏接结束键、连录相位反转）。
                if mic == Some(true) {
                    let settle = match *ended_by {
                        EndedBy::UiOrEsc => SETTLE_UI_MS,
                        EndedBy::TalkKey => SETTLE_KEY_MS,
                    };
                    if *toggle && !*stop_attempted && !talk_keys.is_empty() && elapsed >= settle {
                        if keys_idle {
                            *stop_attempted = true;
                            *stop_tapped_at = Some(now);
                            return StepAction::TapStop {
                                session_id: *session_id,
                                talk_keys: talk_keys.clone(),
                            };
                        }
                        return StepAction::KeepHiding;
                    }
                    // 已经补按过仍不松麦，或按住模式/空热键持续握麦：立刻显形，绝不后台偷录。
                    let should_reveal = if let Some(tapped_at) = *stop_tapped_at {
                        now.saturating_sub(tapped_at) >= POST_TAP_REVEAL_MS
                    } else {
                        elapsed >= 2_000
                    };
                    if should_reveal {
                        self.phase = Phase::Idle;
                        return StepAction::ReleaseAndStop;
                    }
                    return StepAction::KeepHiding;
                }

                // 4. 已确认未录麦且条已缩回空闲小框（过短无输出 / 已完成且未粘贴）。
                if !busy && elapsed >= IDLE_CONFIRM_MS {
                    self.phase = Phase::Idle;
                    return StepAction::ReleaseAndStop;
                }

                // 5. 条仍撑开：区分「明确已停麦在云端整理」与「WASAPI 不可用无法确认」。
                match mic {
                    Some(false) => {
                        let cap = (20_000 + *audio_ms / 5).clamp(PROCESSING_CAP_MIN_MS, PROCESSING_CAP_MAX_MS);
                        if elapsed >= cap {
                            self.phase = Phase::Idle;
                            return StepAction::ReleaseAndStop;
                        }
                    }
                    None => {
                        // WASAPI 不可用：绝不盲按热键；若较长时间没收到粘贴也没缩回，提前显形让用户看见。
                        let cap = FALLBACK_UNKNOWN_MIC_BASE_MS
                            + (*audio_ms / 10).min(FALLBACK_UNKNOWN_MIC_MAX_EXTRA_MS);
                        if !*paste_seen && elapsed >= cap {
                            self.phase = Phase::Idle;
                            return StepAction::ReleaseAndStop;
                        }
                        if *paste_seen && elapsed >= PROCESSING_CAP_MIN_MS {
                            self.phase = Phase::Idle;
                            return StepAction::ReleaseAndStop;
                        }
                    }
                    Some(true) => unreachable!(),
                }

                StepAction::KeepHiding
            }
        }
    }
}

fn ensure_thread() {
    if !WATCHING.swap(true, Ordering::AcqRel)
        && std::thread::Builder::new()
            .name("typeless-bar".into())
            .spawn(watch)
            .is_err()
    {
        WATCHING.store(false, Ordering::Release);
    }
}

pub(super) fn on_session_started(session_id: u64) {
    STATE.lock().unwrap().on_start(session_id);
    ensure_thread();
}

pub(super) fn on_session_ended(
    session_id: u64,
    ended_by: EndedBy,
    toggle: bool,
    talk_keys: Vec<u32>,
    audio_ms: u64,
) {
    let now = win::now_ms();
    STATE
        .lock()
        .unwrap()
        .on_end(session_id, now, ended_by, toggle, talk_keys, audio_ms);
    ensure_thread();
}

pub(super) fn on_paste_swallowed() {
    if let Ok(mut st) = STATE.try_lock() {
        st.on_paste_swallowed();
    }
}

pub(super) fn on_allow_paste(session_id: u64) {
    STATE.lock().unwrap().on_allow_paste(session_id);
}

pub(super) fn stop() {
    STATE.lock().unwrap().on_stop();
}

fn watch() {
    let mut hwnd = 0isize;
    let mut hidden = false;
    let mut last_mic_ms = 0u64;
    let mut cached_mic: Option<bool> = None;

    loop {
        if let Some((started, paste_ms)) = super::take_pending_paste_ms() {
            if let Some(f) = PASTE_SINK.get() {
                f(started, paste_ms);
            }
        }
        let now = win::now_ms();
        let mut state = if hwnd != 0 { probe(hwnd) } else { None };
        if state.is_none() {
            hwnd = find().unwrap_or(0);
            hidden = false;
            state = if hwnd != 0 { probe(hwnd) } else { None };
        }
        let (visible, busy) = state.unwrap_or((false, false));
        if busy {
            LAST_BUSY_MS.store(now, Ordering::Release);
        }

        let need_mic = STATE.lock().unwrap().needs_mic_probe();
        let mic = if need_mic {
            if last_mic_ms == 0 || now.saturating_sub(last_mic_ms) >= MIC_POLL_MS {
                cached_mic = mic_active();
                last_mic_ms = now;
            }
            cached_mic
        } else {
            last_mic_ms = 0;
            cached_mic = None;
            None
        };

        let keys_idle = if mic == Some(true) {
            win::keys_idle_for_synthetic_tap()
        } else {
            false
        };

        let action = STATE.lock().unwrap().step(now, busy, mic, keys_idle);
        let h = HWND(hwnd as _);

        match action {
            StepAction::KeepHiding => {
                if busy && visible {
                    unsafe {
                        let _ = ShowWindowAsync(h, SW_HIDE);
                    }
                    hidden = true;
                } else if hidden && !busy {
                    unsafe {
                        let _ = ShowWindowAsync(h, SW_SHOWNOACTIVATE);
                    }
                    hidden = false;
                }
                set_active(busy);
            }
            StepAction::TapStop {
                session_id,
                talk_keys,
            } => {
                if busy && visible {
                    unsafe {
                        let _ = ShowWindowAsync(h, SW_HIDE);
                    }
                    hidden = true;
                }
                set_active(busy);
                // 再次确认没有新会话插队且用户没在按键，才补发单次停止键。
                let still_same = matches!(
                    STATE.lock().unwrap().phase,
                    Phase::PostStop {
                        session_id: sid,
                        ..
                    } if sid == session_id
                );
                if still_same && win::keys_idle_for_synthetic_tap() {
                    win::tap_keys(&talk_keys);
                    // 强制下次循环立刻刷新 WASAPI 麦状态。
                    last_mic_ms = 0;
                }
            }
            StepAction::ReleaseAndStop => {
                if hidden && hwnd != 0 {
                    unsafe {
                        let _ = ShowWindowAsync(h, SW_SHOWNOACTIVATE);
                    }
                    hidden = false;
                }
                set_active(false);
                WATCHING.store(false, Ordering::Release);
                // 若退出前恰好又开了新录音，无缝接手继续观察。
                if STATE.lock().unwrap().is_idle() || WATCHING.swap(true, Ordering::AcqRel) {
                    return;
                }
                continue;
            }
        }

        std::thread::sleep(POLL);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normal_flow_releases_immediately_after_swallowed_paste_and_idle_bar() {
        let mut m = WatchMachine::new();
        m.on_start(1);
        assert_eq!(m.step(100, true, None, true), StepAction::KeepHiding);
        m.on_end(1, 5_000, EndedBy::TalkKey, true, vec![0xA2, 0xA4], 4_900);
        // 整理中（mic=false, busy=true）持续隐藏，不补按键。
        assert_eq!(m.step(5_700, true, Some(false), true), StepAction::KeepHiding);
        // 吞到晚到粘贴且窗口缩回空闲 → 立刻还原并停止，绝不等 30 秒死超时。
        m.on_paste_swallowed();
        assert_eq!(m.step(6_500, false, Some(false), true), StepAction::ReleaseAndStop);
        assert!(m.is_idle());
    }

    #[test]
    fn tonight_case1_phase_inversion_and_case3_missed_stop_tap_once_then_reveal_if_stuck() {
        let mut m = WatchMachine::new();
        m.on_start(10);
        // 按说话键结束，但 600ms 后 WASAPI 仍确认 Typeless 握着麦克风（21:32 相位反转 或 23:03 漏停）。
        m.on_end(10, 10_000, EndedBy::TalkKey, true, vec![0xA2, 0xA4], 19_000);
        assert_eq!(m.step(10_400, true, Some(true), true), StepAction::KeepHiding);
        // 满 600ms 且键盘空闲：补按一次停止键。
        assert_eq!(
            m.step(10_600, true, Some(true), true),
            StepAction::TapStop {
                session_id: 10,
                talk_keys: vec![0xA2, 0xA4],
            }
        );
        // 补按之后绝不二次补按；若 1500ms 内仍握麦，立刻撤回隐藏让用户看见。
        assert_eq!(m.step(11_500, true, Some(true), true), StepAction::KeepHiding);
        assert_eq!(m.step(12_100, true, Some(true), true), StepAction::ReleaseAndStop);
    }

    #[test]
    fn ui_done_or_cancel_never_blind_taps_when_typeless_already_stopped() {
        let mut m = WatchMachine::new();
        m.on_start(20);
        // 复现 11:17:26 / 19:08:01：取消时 Typeless 其实已经在整理或空闲（mic=false），绝不盲按反手重开！
        m.on_end(20, 20_000, EndedBy::UiOrEsc, true, vec![0xA2, 0xA4], 3_000);
        assert_eq!(m.step(20_300, true, Some(false), true), StepAction::KeepHiding);
        assert_eq!(m.step(21_000, true, Some(false), true), StepAction::KeepHiding);

        // 若 WASAPI 确认 Typeless 确实还在录麦（点 ✓ 或 ×），180ms 后只补停一次。
        let mut m2 = WatchMachine::new();
        m2.on_start(21);
        m2.on_end(21, 30_000, EndedBy::UiOrEsc, true, vec![0xA2, 0xA4], 8_000);
        assert_eq!(
            m2.step(30_200, true, Some(true), true),
            StepAction::TapStop {
                session_id: 21,
                talk_keys: vec![0xA2, 0xA4],
            }
        );
        // 补停成功松麦并进入整理 → 继续藏到贴完并空闲。
        assert_eq!(m2.step(30_800, true, Some(false), true), StepAction::KeepHiding);
        m2.on_paste_swallowed();
        assert_eq!(m2.step(32_000, false, Some(false), true), StepAction::ReleaseAndStop);
    }

    #[test]
    fn unavailable_wasapi_never_blind_taps_and_reveals_early() {
        let mut m = WatchMachine::new();
        m.on_start(30);
        m.on_end(30, 1_000, EndedBy::UiOrEsc, true, vec![0xA2, 0xA4], 10_000);
        // mic == None 时绝不返回 TapStop，且 13s（12s + 10s/10）后主动显形而非闷藏 31s。
        assert_eq!(m.step(2_000, true, None, true), StepAction::KeepHiding);
        assert_eq!(m.step(13_999, true, None, true), StepAction::KeepHiding);
        assert_eq!(m.step(14_000, true, None, true), StepAction::ReleaseAndStop);
    }
}
