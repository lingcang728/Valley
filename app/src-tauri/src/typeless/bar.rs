//! Typeless 的录音条。它录音、整理、出结果时把一个标题为 Status 的透明窗口（`Chrome_WidgetWin_1`）
//! 从左上角的空闲小框（250% 缩放下 76×88）撑成屏幕下方的一大块，条就画在里面，常常盖住山谷的胶囊。
//! 山谷录音和等它结果的这段时间把这个窗口藏起来，它回到空闲大小再还原。
//! 2026-12-16 实测：藏起来以后它照常录完、照常往历史库写记录，也不会自己再显示出来。

use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU64, Ordering};
use std::sync::OnceLock;
use std::time::Duration;

use windows::core::w;
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowExW, GetWindowRect, IsWindow, IsWindowVisible, ShowWindowAsync, SW_HIDE, SW_SHOWNOACTIVATE,
    SetWindowPos, SWP_ASYNCWINDOWPOS, SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER,
};

use crate::win;

/// 到这个时刻（`win::now_ms`）之前，Typeless 的条一撑开就藏。录音期间是 `u64::MAX`。
static HIDE_UNTIL: AtomicU64 = AtomicU64::new(0);
static WATCHING: AtomicBool = AtomicBool::new(false);
const HIDDEN: i32 = i32::MIN;
static DEMO_X: AtomicI32 = AtomicI32::new(HIDDEN);
/// 藏着的这段时间 Typeless 在录或在整理：胶囊左边的小球跟着它。
static ACTIVE: AtomicBool = AtomicBool::new(false);
static SINK: OnceLock<Box<dyn Fn(bool) + Send + Sync>> = OnceLock::new();

/// 空闲时是几十像素的小框，干活时是几百上千像素的一大块。
const BUSY_PX: i32 = 200;
/// 藏得慢了它的条会闪一下。
const POLL: Duration = Duration::from_millis(15);

pub fn on_change(f: impl Fn(bool) + Send + Sync + 'static) {
    let _ = SINK.set(Box::new(f));
}

pub fn active() -> bool {
    ACTIVE.load(Ordering::Acquire)
}

fn set_active(on: bool) {
    if ACTIVE.swap(on, Ordering::AcqRel) != on {
        if let Some(f) = SINK.get() { f(on); }
    }
}

fn find() -> Option<isize> {
    let mut after = None;
    loop {
        let h = unsafe { FindWindowExW(None, after, w!("Chrome_WidgetWin_1"), w!("Status")) }.ok()?;
        if h.is_invalid() { return None; }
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
        if !IsWindow(Some(h)).as_bool() { return None; }
        let mut r = RECT::default();
        GetWindowRect(h, &mut r).ok()?;
        Some((IsWindowVisible(h).as_bool(), r.right - r.left >= BUSY_PX || r.bottom - r.top >= BUSY_PX))
    }
}

/// Typeless 的条现在撑开着（在录、在整理或在出结果）。
pub(super) fn busy() -> bool {
    find().and_then(probe).is_some_and(|(_, busy)| busy)
}

/// 上次山谷没来得及还原就退出了（被杀、被替换）：它空闲时的小框本来是显示着的。
pub(super) fn restore() {
    if let Some(h) = find() {
        if probe(h).is_some_and(|(visible, busy)| !visible && !busy) {
            unsafe { let _ = ShowWindowAsync(HWND(h as _), SW_SHOWNOACTIVATE); }
        }
    }
}

pub(super) fn stop() {
    HIDE_UNTIL.store(0, Ordering::Release);
}

pub(super) fn watch_until(until: u64, right_x: Option<i32>) {
    DEMO_X.store(right_x.unwrap_or(HIDDEN), Ordering::Release);
    HIDE_UNTIL.store(until, Ordering::Release);
    if !WATCHING.swap(true, Ordering::AcqRel)
        && std::thread::Builder::new().name("typeless-bar".into()).spawn(watch).is_err() {
        WATCHING.store(false, Ordering::Release);
    }
}

fn watch() {
    let mut hwnd = 0isize;
    let mut hidden = false;
    loop {
        let watching = win::now_ms() < HIDE_UNTIL.load(Ordering::Acquire);
        let x = DEMO_X.load(Ordering::Acquire);
        let hiding = watching && x == HIDDEN;
        let mut state = if hwnd != 0 { probe(hwnd) } else { None };
        if state.is_none() {
            hwnd = find().unwrap_or(0);
            hidden = false;
            state = if hwnd != 0 { probe(hwnd) } else { None };
        }
        let (visible, busy) = state.unwrap_or((false, false));
        let h = HWND(hwnd as _);
        if watching && !hiding && busy && visible {
            // 只平移录音中的原生条。空闲小窗由 Typeless 自己管理。
            unsafe {
                let mut r = RECT::default();
                if GetWindowRect(h, &mut r).is_ok() {
                    let left = x - (r.right - r.left) / 2;
                    if (left - r.left).abs() > 1 {
                        let _ = SetWindowPos(h, None, left, r.top, 0, 0,
                            SWP_ASYNCWINDOWPOS | SWP_NOACTIVATE | SWP_NOSIZE | SWP_NOZORDER);
                    }
                }
            }
        } else if hiding && busy && visible {
            unsafe { let _ = ShowWindowAsync(h, SW_HIDE); }
            hidden = true;
        } else if hidden && (!busy || !hiding) {
            // 回到空闲小框，或者等过了头（它的结果卡片一直没关）：还给它。
            unsafe { let _ = ShowWindowAsync(h, SW_SHOWNOACTIVATE); }
            hidden = false;
        }
        set_active(hiding && busy);
        if !watching && !hidden {
            WATCHING.store(false, Ordering::Release);
            // 刚好又开始一段录音：那边的 hide_until 看到 WATCHING 还是 true 就没起新线程，这里接着看。
            if win::now_ms() >= HIDE_UNTIL.load(Ordering::Acquire) || WATCHING.swap(true, Ordering::AcqRel) {
                return;
            }
            continue;
        }
        std::thread::sleep(POLL);
    }
}
