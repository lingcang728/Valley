//! Windows 核心适配：
//! - 三层零掉线全局热键：
//!   1. 零堆分配、O(活跃键) 的 WH_KEYBOARD_LL 低级键盘钩子（精确区分左右修饰键、支持纯修饰键、吞掉触发键并瞬时抑制 Alt 菜单栏）；
//!   2. Raw Input (WM_INPUT + RIDEV_INPUTSINK) 键盘直通监控与兜底：绝不受鼠标移动干扰，主钩子被系统 200ms 超时摘除或被前台/WebView/其它钩子吞掉时，当场兜底触发并自动重装主钩子；
//!   3. RegisterHotKey (WM_HOTKEY) 内核级兜底：对含非修饰键的组合（如 Left Alt + Q）在管理员高权限窗口前台（UIPI 拦截钩子和 Raw Input）时照样能唤起，与前两层 200ms 去重绝不双触发。
//! - 焦点探测（UI 自动化）、修饰键等待、粘贴、剪贴板序号检测。
//! - 胶囊窗口：不抢焦点、多屏真 DPI 定位、无焦点/桌面/全屏置顶显示。
//! - 作业对象：子进程随山谷一起退出，不留孤儿显存占用。

use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use windows::core::{w, Interface, PWSTR};
use windows::Win32::Foundation::{CloseHandle, HANDLE, HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MonitorFromPoint, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED,
};
use windows::Win32::System::DataExchange::GetClipboardSequenceNumber;
use windows::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
    SetInformationJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
    JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::{
    OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::Accessibility::*;
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, MapVirtualKeyW, RegisterHotKey, SendInput, UnregisterHotKey,
    HOT_KEY_MODIFIERS, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYBD_EVENT_FLAGS,
    KEYEVENTF_KEYUP, MAPVK_VSC_TO_VK_EX, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, MOD_WIN,
    VIRTUAL_KEY, VK_CONTROL, VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT, VK_V,
};
use windows::Win32::UI::Input::{
    GetRawInputData, RegisterRawInputDevices, HRAWINPUT, RAWINPUT, RAWINPUTDEVICE, RAWINPUTHEADER,
    RIDEV_INPUTSINK, RIDEV_REMOVE, RID_INPUT, RIM_TYPEKEYBOARD, RIM_TYPEMOUSE,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, CreateWindowExW, DefWindowProcW, DispatchMessageW, GetClassNameW, GetCursorPos,
    GetForegroundWindow, GetMessageW, GetWindowLongPtrW, GetWindowRect, GetWindowThreadProcessId, PostMessageW,
    RI_MOUSE_LEFT_BUTTON_DOWN, RI_MOUSE_LEFT_BUTTON_UP, RI_MOUSE_RIGHT_BUTTON_DOWN,
    RI_MOUSE_WHEEL, RI_MOUSE_HWHEEL,
    RegisterClassW, SetWindowLongPtrW, SetWindowPos, SetWindowsHookExW, ShowWindow,
    TranslateMessage, UnhookWindowsHookEx, GWL_EXSTYLE, HC_ACTION, HHOOK, HWND_MESSAGE,
    HWND_TOPMOST, KBDLLHOOKSTRUCT, LLKHF_INJECTED, LLKHF_UP, MSG, SWP_NOACTIVATE, SWP_SHOWWINDOW,
    SW_HIDE, SW_SHOWNOACTIVATE, WH_KEYBOARD_LL, WM_APP, WM_HOTKEY, WM_INPUT, WM_KEYDOWN,
    WM_SYSKEYDOWN, WNDCLASSW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
};

// ------------------------------------------------------------------ 热键

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    Shake,
    Selected(isize),
    SelectionCleared,
    /// 说话键的组合刚好凑齐。
    TalkDown,
    /// 说话键组合里松开了一个。
    TalkUp,
    /// 说话键还按着，又按了别的键：多半是在用 Ctrl+Alt+某键 这类快捷键。
    TalkAbort,
    /// 录音或处理中按了 Esc（这时 Esc 不会传给前台程序）。
    Esc,
    /// 粘贴上一条的组合凑齐了。
    PasteLast,
}

/// 山谷自己发出的按键带这个标记，钩子据此跳过。
const OURS: usize = 0x5641_4C4C;
const VK_ESC: u32 = 0x1B;
const VK_ENTER: u32 = 0x0D;
const VK_LMENU_U32: u32 = 0xA4;
const VK_RMENU_U32: u32 = 0xA5;
const VK_MENU_U32: u32 = 0x12;
const VK_LCONTROL_U32: u32 = 0xA2;
const VK_RCONTROL_U32: u32 = 0xA3;
const VK_CONTROL_U32: u32 = 0x11;
const VK_LSHIFT_U32: u32 = 0xA0;
const VK_RSHIFT_U32: u32 = 0xA1;
const VK_SHIFT_U32: u32 = 0x10;
const VK_LWIN_U32: u32 = 0x5B;
const VK_RWIN_U32: u32 = 0x5C;

const RI_BREAK: u16 = 0x0001;
const RI_E0: u16 = 0x0002;

const WM_APP_MOUSE: u32 = WM_APP + 4;
const WM_APP_REBIND: u32 = WM_APP + 1;
const WM_APP_SUPPRESS_ALT: u32 = WM_APP + 2;
const WM_APP_CAPTURE_STATE: u32 = WM_APP + 3;

const HOTKEY_ID_TALK: i32 = 1;
const HOTKEY_ID_PASTE: i32 = 2;

static EPOCH: OnceLock<Instant> = OnceLock::new();
fn now_ms() -> u64 {
    EPOCH.get_or_init(Instant::now).elapsed().as_millis() as u64
}

static SINK: OnceLock<Box<dyn Fn(Key) + Send + Sync>> = OnceLock::new();
/// 钩子线程隐藏消息窗口（用于 Raw Input、RegisterHotKey、热更新绑定与异步发 0xE8）。
static MSG_HWND: AtomicIsize = AtomicIsize::new(0);
/// 当前按着的键（WH_KEYBOARD_LL 视角，256 位）。
static DOWN: [AtomicU64; 4] = [AtomicU64::new(0), AtomicU64::new(0), AtomicU64::new(0), AtomicU64::new(0)];
/// Raw Input 独立追踪的物理按键状态（256 位），在主钩子失效时立刻兜底。
static RAW_DOWN: [AtomicU64; 4] = [AtomicU64::new(0), AtomicU64::new(0), AtomicU64::new(0), AtomicU64::new(0)];
/// 被山谷吞掉按下的键，它的松开也要吞掉。
static SWALLOWED: [AtomicU64; 4] = [AtomicU64::new(0), AtomicU64::new(0), AtomicU64::new(0), AtomicU64::new(0)];
/// 两组绑定，每个键码占一个字节打包进 u64（最多 8 个键）。
static TALK: AtomicU64 = AtomicU64::new(0);
static PASTE: AtomicU64 = AtomicU64::new(0);
static TALK_ACTIVE: AtomicBool = AtomicBool::new(false);
static TALK_OTHER: AtomicBool = AtomicBool::new(false);
/// 主控线程在录音或处理时置位：这时 Esc 归山谷。
pub static BUSY: AtomicBool = AtomicBool::new(false);
/// 最近一次按回车的系统时间（单调毫秒），纠错学习用来判断「发出去了」。
pub static ENTER_AT: AtomicU32 = AtomicU32::new(0);
/// 录新快捷键：设置窗口点了「改」之后，下一组按键交给它，不触发任何功能。
static CAPTURE: Mutex<Option<(Vec<u32>, Sender<Vec<u32>>)>> = Mutex::new(None);
/// WH_KEYBOARD_LL 最近一次看到任意键盘事件的单调时间（ms）。
static LAST_HOOK_MS: AtomicU64 = AtomicU64::new(0);
/// 最近一次成功触发 TalkDown / PasteLast 的单调时间（ms），三层之间防重复触发。
static LAST_TALK_FIRE_MS: AtomicU64 = AtomicU64::new(0);
static LAST_PASTE_FIRE_MS: AtomicU64 = AtomicU64::new(0);
/// 当前是否处于录键状态（录键时临时卸载 RegisterHotKey，避免系统吞掉正在录的旧快捷键）。
static CAPTURING: AtomicBool = AtomicBool::new(false);

/// 和 Typeless 共用说话键（用户 2026-12-15 定：Typeless 在后台跟录，攒双录历史做对照）：
/// 说话键不注册 RegisterHotKey、钩子里也不吞，Typeless 同样收得到。
static SHARED_TALK: AtomicBool = AtomicBool::new(false);
/// 到这个时刻（now_ms）之前，别的程序注入的 Ctrl+V 吞掉——Typeless 比山谷晚 5 秒左右才出结果，
/// 不拦的话你已经发送了它又贴一遍。真人按的 Ctrl+V 不带 LLKHF_INJECTED，山谷自己的带 OURS，都不受影响。
static FOREIGN_PASTE_UNTIL: AtomicU64 = AtomicU64::new(0);


#[inline]
fn bit(set: &[AtomicU64; 4], vk: u32) -> bool {
    let vk = (vk & 0xFF) as usize;
    set[vk / 64].load(Ordering::Relaxed) & (1u64 << (vk % 64)) != 0
}
#[inline]
fn set_bit(set: &[AtomicU64; 4], vk: u32, on: bool) {
    let vk = (vk & 0xFF) as usize;
    if on {
        set[vk / 64].fetch_or(1u64 << (vk % 64), Ordering::Relaxed);
    } else {
        set[vk / 64].fetch_and(!(1u64 << (vk % 64)), Ordering::Relaxed);
    }
}
#[inline]
fn clear_bits(set: &[AtomicU64; 4]) {
    for w in set {
        w.store(0, Ordering::Relaxed);
    }
}
#[inline]
fn down_count(set: &[AtomicU64; 4]) -> u32 {
    set.iter().map(|w| w.load(Ordering::Relaxed).count_ones()).sum()
}

pub fn pack(keys: &[u32]) -> u64 {
    keys.iter()
        .take(8)
        .enumerate()
        .fold(0u64, |acc, (i, &k)| acc | (((k & 0xFF) as u64) << (i * 8)))
}

#[inline]
fn packed_len(p: u64) -> u32 {
    let mut n = 0u32;
    let mut x = p;
    while x != 0 {
        if (x & 0xFF) != 0 {
            n += 1;
        }
        x >>= 8;
    }
    n
}

#[inline]
fn packed_contains(p: u64, vk: u32) -> bool {
    let target = vk & 0xFF;
    if target == 0 {
        return false;
    }
    let mut x = p;
    while x != 0 {
        if (x & 0xFF) as u32 == target {
            return true;
        }
        x >>= 8;
    }
    false
}

#[inline]
fn packed_has_alt(p: u64) -> bool {
    packed_contains(p, VK_LMENU_U32) || packed_contains(p, VK_RMENU_U32) || packed_contains(p, VK_MENU_U32)
}

#[inline]
fn packed_all_down(p: u64, set: &[AtomicU64; 4]) -> bool {
    if p == 0 {
        return false;
    }
    let mut x = p;
    let mut any = false;
    while x != 0 {
        let k = (x & 0xFF) as u32;
        if k != 0 {
            any = true;
            if !bit(set, k) {
                return false;
            }
        }
        x >>= 8;
    }
    any
}

#[inline]
fn packed_complete(p: u64, vk: u32, set: &[AtomicU64; 4]) -> bool {
    let n = packed_len(p);
    n > 0 && packed_contains(p, vk) && packed_all_down(p, set) && down_count(set) == n
}

/// 只用来压住 Alt 菜单栏的空键，不代表按了别的键。
fn is_dummy(vk: u32) -> bool {
    matches!(vk, 0xE8 | 0xFC | 0xFF)
}

// 说话键诊断：只记修饰键、说话键、空键和山谷发出的说话事件，不记任何会打出字的键。
// 每项：时间(ms, 高 32 位) | 注入来源 dwExtraInfo 低 16 位 << 16 | 注入 << 12 | 松开 << 11 | 键码（0x100+ 是说话事件）。
static KEY_TRACE: [AtomicU64; 64] = [const { AtomicU64::new(0) }; 64];
static KEY_TRACE_N: AtomicU64 = AtomicU64::new(0);

fn trace_key(now: u64, vk: u32, down: bool, injected: Option<usize>) {
    let i = KEY_TRACE_N.fetch_add(1, Ordering::Relaxed) as usize % KEY_TRACE.len();
    let extra = injected.map_or(0, |e| (e as u64 & 0xFFFF) << 16 | 1 << 12);
    KEY_TRACE[i].store((now & 0xFFFF_FFFF) << 32 | extra | u64::from(!down) << 11 | u64::from(vk & 0x7FF), Ordering::Relaxed);
}

/// 取出上次以来记下的说话键事件，按时间排好，写成一行。
pub fn take_key_trace() -> String {
    static DONE: AtomicU64 = AtomicU64::new(0);
    let n = KEY_TRACE_N.load(Ordering::Relaxed);
    let from = DONE.swap(n, Ordering::Relaxed).max(n.saturating_sub(KEY_TRACE.len() as u64));
    let mut out = String::new();
    let mut t0 = None;
    for k in from..n {
        let e = KEY_TRACE[(k as usize) % KEY_TRACE.len()].load(Ordering::Relaxed);
        let (t, vk) = ((e >> 32) as i64, (e & 0x7FF) as u32);
        let base = *t0.get_or_insert(t);
        let name = match vk {
            0x100 => "说话↓".to_owned(),
            0x101 => "说话↑".to_owned(),
            0x102 => "误触取消".to_owned(),
            0xA2 => "LCtrl".to_owned(), 0xA3 => "RCtrl".to_owned(), 0xA4 => "LAlt".to_owned(), 0xA5 => "RAlt".to_owned(),
            0xA0 => "LShift".to_owned(), 0xA1 => "RShift".to_owned(), 0x5B => "LWin".to_owned(),
            v => format!("{v:02X}"),
        };
        let updown = if vk >= 0x100 { "" } else if e & 1 << 11 != 0 { "↑" } else { "↓" };
        let src = if e & 1 << 12 != 0 { format!("(模拟{:X})", (e >> 16) & 0xFFFF) } else { String::new() };
        out.push_str(&format!(" +{}{name}{updown}{src}", t - base));
    }
    out
}

pub fn is_modifier(vk: u32) -> bool {
    matches!(vk, 0x10..=0x12 | 0xA0..=0xA5 | 0x5B | 0x5C)
}

/// 把打包后的绑定转换成 RegisterHotKey 参数：仅当包含至少一个修饰键且恰好一个普通键时才注册。
fn packed_to_reg_hotkey(p: u64) -> Option<(HOT_KEY_MODIFIERS, u32)> {
    let mut mods = HOT_KEY_MODIFIERS(0);
    let mut main_vk = 0u32;
    let mut main_count = 0u32;
    let mut x = p;
    while x != 0 {
        let k = (x & 0xFF) as u32;
        x >>= 8;
        if k == 0 {
            continue;
        }
        match k {
            VK_LMENU_U32 | VK_RMENU_U32 | VK_MENU_U32 => mods |= MOD_ALT,
            VK_LCONTROL_U32 | VK_RCONTROL_U32 | VK_CONTROL_U32 => mods |= MOD_CONTROL,
            VK_LSHIFT_U32 | VK_RSHIFT_U32 | VK_SHIFT_U32 => mods |= MOD_SHIFT,
            VK_LWIN_U32 | VK_RWIN_U32 => mods |= MOD_WIN,
            _ => {
                main_vk = k;
                main_count += 1;
            }
        }
    }
    if mods.0 != 0 && main_count == 1 {
        Some((mods | MOD_NOREPEAT, main_vk))
    } else {
        None
    }
}

/// 校验 RegisterHotKey 触发时，左右修饰键是否与用户设定冲突（如绑了左 Alt，但用户实际只按了右 Alt）。
unsafe fn side_modifiers_compatible(p: u64) -> bool {
    let is_down = |vk: u32| (GetAsyncKeyState(vk as i32) as u16 & 0x8000) != 0;
    let pairs = [
        (VK_LMENU_U32, VK_RMENU_U32),
        (VK_LCONTROL_U32, VK_RCONTROL_U32),
        (VK_LSHIFT_U32, VK_RSHIFT_U32),
        (VK_LWIN_U32, VK_RWIN_U32),
    ];
    for (left, right) in pairs {
        let want_l = packed_contains(p, left);
        let want_r = packed_contains(p, right);
        if want_l && !want_r && is_down(right) && !is_down(left) {
            return false;
        }
        if want_r && !want_l && is_down(left) && !is_down(right) {
            return false;
        }
    }
    true
}

/// O(活跃键数) 同步失效按键：只扫 DOWN 里真正为 1 的位（通常 0-2 位），并同步清理卡死的 TALK_ACTIVE。
unsafe fn sync_stale_down(set: &[AtomicU64; 4], current_vk: u32, talk: u64) {
    for word_idx in 0..4 {
        let mut w = set[word_idx].load(Ordering::Relaxed);
        while w != 0 {
            let bit_idx = w.trailing_zeros();
            w &= w - 1;
            let k = (word_idx as u32) * 64 + bit_idx;
            if k == 0 || k == current_vk {
                continue;
            }
            if (GetAsyncKeyState(k as i32) as u16 & 0x8000) == 0 {
                set_bit(set, k, false);
                if TALK_ACTIVE.load(Ordering::Relaxed) && packed_contains(talk, k) {
                    TALK_ACTIVE.store(false, Ordering::Relaxed);
                    send(Key::TalkUp);
                }
            }
        }
    }
    // 兜底：如果 TALK_ACTIVE 仍为 true，但 talk 里已有键物理上松开了，强制解锁，绝不永久卡死。
    if TALK_ACTIVE.load(Ordering::Relaxed) && talk != 0 {
        let mut x = talk;
        while x != 0 {
            let k = (x & 0xFF) as u32;
            x >>= 8;
            if k != 0 && k != current_vk && (GetAsyncKeyState(k as i32) as u16 & 0x8000) == 0 {
                set_bit(set, k, false);
                TALK_ACTIVE.store(false, Ordering::Relaxed);
                send(Key::TalkUp);
                break;
            }
        }
    }
}

fn post_msg(msg: u32, wp: usize) {
    let h = MSG_HWND.load(Ordering::Relaxed);
    if h != 0 {
        unsafe {
            let _ = PostMessageW(Some(HWND(h as _)), msg, WPARAM(wp), LPARAM(0));
        }
    }
}

/// 山谷这次录音结束（松键或取消）时调用：共用说话键时，从现在起 `ms` 毫秒内拦 Typeless 的那次粘贴。
pub fn block_typeless_paste(ms: u64) {
    if SHARED_TALK.load(Ordering::Relaxed) {
        FOREIGN_PASTE_UNTIL.store(now_ms() + ms, Ordering::Relaxed);
    }
}

/// 换绑定。设置窗口改了快捷键之后调用，立刻生效并更新内核级 RegisterHotKey。
pub fn set_bindings(talk: &[u32], paste: &[u32], shared: bool) {
    SHARED_TALK.store(shared, Ordering::Relaxed);
    TALK.store(pack(talk), Ordering::Relaxed);
    PASTE.store(pack(paste), Ordering::Relaxed);
    TALK_ACTIVE.store(false, Ordering::Relaxed);
    TALK_OTHER.store(false, Ordering::Relaxed);
    post_msg(WM_APP_REBIND, 0);
}

/// 等用户按下一组键再全部松开，返回这组键（按下的先后顺序）。超时或只按了 Esc 返回空。
pub fn capture(timeout: Duration) -> Vec<u32> {
    let (tx, rx) = std::sync::mpsc::channel();
    CAPTURING.store(true, Ordering::SeqCst);
    post_msg(WM_APP_CAPTURE_STATE, 1);
    *CAPTURE.lock().unwrap() = Some((Vec::new(), tx));
    let got = rx.recv_timeout(timeout).unwrap_or_default();
    *CAPTURE.lock().unwrap() = None;
    CAPTURING.store(false, Ordering::SeqCst);
    post_msg(WM_APP_CAPTURE_STATE, 0);
    if got == [VK_ESC] {
        Vec::new()
    } else {
        got
    }
}

/// 设置窗口自己先收到了这组键：结束等待，结果以设置窗口为准。
pub fn cancel_capture() {
    if let Some((_, tx)) = CAPTURE.lock().unwrap().take() {
        let _ = tx.send(Vec::new());
    }
    CAPTURING.store(false, Ordering::SeqCst);
    post_msg(WM_APP_CAPTURE_STATE, 0);
}

struct HookThreadState {
    hook: isize,
    last_reinstall: Instant,
}

static HOOK_STATE: OnceLock<Mutex<HookThreadState>> = OnceLock::new();

unsafe fn install_ll_hook() -> isize {
    let module = GetModuleHandleW(None).ok().map(|m| m.into());
    match SetWindowsHookExW(WH_KEYBOARD_LL, Some(kbd_proc), module, 0) {
        Ok(h) => h.0 as isize,
        Err(e) => {
            eprintln!("键盘钩子装不上：{e}");
            0
        }
    }
}

unsafe fn sync_reg_hotkeys(hwnd: HWND) {
    let _ = UnregisterHotKey(Some(hwnd), HOTKEY_ID_TALK);
    let _ = UnregisterHotKey(Some(hwnd), HOTKEY_ID_PASTE);
    if CAPTURING.load(Ordering::Relaxed) {
        return;
    }
    if !SHARED_TALK.load(Ordering::Relaxed) {
        if let Some((mods, vk)) = packed_to_reg_hotkey(TALK.load(Ordering::Relaxed)) {
            let _ = RegisterHotKey(Some(hwnd), HOTKEY_ID_TALK, mods, vk);
        }
    }
    if let Some((mods, vk)) = packed_to_reg_hotkey(PASTE.load(Ordering::Relaxed)) {
        let _ = RegisterHotKey(Some(hwnd), HOTKEY_ID_PASTE, mods, vk);
    }
}

/// 只有 Raw Input 真实收到键盘事件且 WH_KEYBOARD_LL 没看到时，才重装主钩子（绝不再被鼠标移动误触发）。
unsafe fn heal_ll_hook_if_needed() {
    let Some(cell) = HOOK_STATE.get() else { return };
    let Ok(mut st) = cell.try_lock() else { return };
    if st.last_reinstall.elapsed() < Duration::from_secs(2) {
        return;
    }
    if st.hook != 0 {
        let _ = UnhookWindowsHookEx(HHOOK(st.hook as _));
        st.hook = 0;
    }
    clear_bits(&DOWN);
    clear_bits(&SWALLOWED);
    TALK_ACTIVE.store(false, Ordering::Relaxed);
    TALK_OTHER.store(false, Ordering::Relaxed);
    st.hook = install_ll_hook();
    st.last_reinstall = Instant::now();
}

unsafe fn resolve_raw_vk(vkey: u16, make_code: u16, flags: u16) -> Option<u32> {
    if vkey == 0 || vkey == 0xFF {
        return None;
    }
    let e0 = (flags & RI_E0) != 0;
    let vk = match vkey as u32 {
        VK_SHIFT_U32 => {
            let mapped = MapVirtualKeyW(make_code as u32, MAPVK_VSC_TO_VK_EX);
            if mapped == VK_LSHIFT_U32 || mapped == VK_RSHIFT_U32 {
                mapped
            } else if make_code == 0x36 {
                VK_RSHIFT_U32
            } else {
                VK_LSHIFT_U32
            }
        }
        VK_CONTROL_U32 => {
            if e0 {
                VK_RCONTROL_U32
            } else {
                VK_LCONTROL_U32
            }
        }
        VK_MENU_U32 => {
            if e0 {
                VK_RMENU_U32
            } else {
                VK_LMENU_U32
            }
        }
        other => other & 0xFF,
    };
    Some(vk)
}

static SHAKE_ENABLED: AtomicBool = AtomicBool::new(false);
static RECENT_SELECTION: AtomicBool = AtomicBool::new(false);
static SELECTION_ENABLED: AtomicBool = AtomicBool::new(false);
pub(crate) static ORB_HWND: AtomicIsize = AtomicIsize::new(0);
pub(crate) static ORB: AtomicU64 = AtomicU64::new(0);

pub fn set_mouse(shake: bool, selection: bool) {
    SHAKE_ENABLED.store(shake, Ordering::Release);
    SELECTION_ENABLED.store(selection, Ordering::Release);
    post_msg(WM_APP_MOUSE, 0);
}

unsafe fn sync_mouse(hwnd: HWND) {
    let enabled = SHAKE_ENABLED.load(Ordering::Acquire) || SELECTION_ENABLED.load(Ordering::Acquire);
    let device = RAWINPUTDEVICE {
        usUsagePage: 1, usUsage: 2,
        dwFlags: if enabled { RIDEV_INPUTSINK } else { RIDEV_REMOVE },
        hwndTarget: if enabled { hwnd } else { HWND::default() },
    };
    let _ = RegisterRawInputDevices(&[device], std::mem::size_of::<RAWINPUTDEVICE>() as u32);
}

fn forget_gesture() {
    if RECENT_SELECTION.swap(false, Ordering::Relaxed) { send(Key::SelectionCleared); }
}

unsafe fn mouse_motion(buttons: u32) {
    use windows::Win32::UI::WindowsAndMessaging::{GetAncestor, WindowFromPoint, GA_ROOT};
    thread_local! {
        static SHAKE: std::cell::RefCell<crate::shake::Shake> = Default::default();
        static DOWN_AT: std::cell::Cell<Option<POINT>> = const { std::cell::Cell::new(None) };
    }
    if buttons & (RI_MOUSE_RIGHT_BUTTON_DOWN | RI_MOUSE_WHEEL | RI_MOUSE_HWHEEL) != 0 {
        DOWN_AT.with(|start| start.set(None));
        forget_gesture();
    }
    if buttons & (RI_MOUSE_LEFT_BUTTON_DOWN | RI_MOUSE_LEFT_BUTTON_UP) != 0 {
        DOWN_AT.with(|start| {
            let mut pt = POINT::default();
            if !SELECTION_ENABLED.load(Ordering::Relaxed) || BUSY.load(Ordering::Relaxed)
                || GetCursorPos(&mut pt).is_err() {
                start.set(None);
            } else if buttons & RI_MOUSE_LEFT_BUTTON_DOWN != 0 {
                let root = GetAncestor(WindowFromPoint(pt), GA_ROOT).0 as isize;
                if root == ORB_HWND.load(Ordering::Relaxed) {
                    start.set(None);
                    return;
                }
                forget_gesture();
                start.set(Some(pt));
            } else if start.take().is_some_and(|p| (pt.x - p.x).abs().max((pt.y - p.y).abs()) >= 8) {
                RECENT_SELECTION.store(true, Ordering::Relaxed);
                send(Key::Selected(foreground()));
            }
        });
    }
    if !SHAKE_ENABLED.load(Ordering::Relaxed) || ORB.load(Ordering::Relaxed) != 0 { return; }
    SHAKE.with(|state| {
        let mut state = state.borrow_mut();
        let now = now_ms();
        if buttons != 0 { state.reset(); return; }
        if !state.ready(now) { return; }
        if BUSY.load(Ordering::Relaxed) || CAPTURING.load(Ordering::Relaxed)
            || !SHAKE_ENABLED.load(Ordering::Acquire)
            || [1, 2, 4].iter().any(|&vk| GetAsyncKeyState(vk) < 0)
        {
            state.reset();
            return;
        }
        let mut point = POINT::default();
        if GetCursorPos(&mut point).is_err() { return; }
        // 每轮手势固定一个比例，避免在高回报率鼠标的每个包里查显示器。
        if state.sample(now, [point.x, point.y], || {
            let mut x = 96;
            let mut y = 96;
            let _ = GetDpiForMonitor(MonitorFromPoint(point, MONITOR_DEFAULTTONEAREST), MDT_EFFECTIVE_DPI, &mut x, &mut y);
            x
        }) {
            send(Key::Shake);
        }
    });
}

unsafe fn handle_raw_input(lparam: LPARAM) {
    // 键鼠包定长。直接写入对齐的结构体，避免高回报率鼠标每个包两次系统调用。
    let mut raw = RAWINPUT::default();
    let mut size = std::mem::size_of::<RAWINPUT>() as u32;
    let hdr_size = std::mem::size_of::<RAWINPUTHEADER>() as u32;
    let read = GetRawInputData(HRAWINPUT(lparam.0 as _), RID_INPUT,
        Some((&mut raw as *mut RAWINPUT).cast()), &mut size, hdr_size);
    if read == u32::MAX || read < hdr_size { return; }
    if raw.header.dwType == RIM_TYPEMOUSE.0 {
        mouse_motion(raw.data.mouse.Anonymous.Anonymous.usButtonFlags as u32);
        return;
    }
    if raw.header.dwType != RIM_TYPEKEYBOARD.0 {
        return;
    }
    let kb = raw.data.keyboard;
    let Some(vk) = resolve_raw_vk(kb.VKey, kb.MakeCode, kb.Flags) else {
        return;
    };
    let down = (kb.Flags & RI_BREAK) == 0;
    let now = now_ms();

    if down {
        set_bit(&RAW_DOWN, vk, true);
    } else {
        set_bit(&RAW_DOWN, vk, false);
    }

    // 正常情况下 WH_KEYBOARD_LL 比 WM_INPUT 早几毫秒触发；如果超过 80ms 没看到主钩子事件，
    // 说明主钩子已被系统摘除或被前台阻断，立刻用 Raw Input 兜底并自愈主钩子！
    let hook_silent = now.saturating_sub(LAST_HOOK_MS.load(Ordering::Relaxed)) > 80;
    if !hook_silent {
        return;
    }

    heal_ll_hook_if_needed();

    // 录键兜底
    if CAPTURING.load(Ordering::Relaxed) {
        if let Ok(mut cap) = CAPTURE.try_lock() {
            if let Some((list, _)) = cap.as_mut() {
                if down && !list.contains(&vk) {
                    list.push(vk);
                }
                if !down && !list.is_empty() && list.iter().all(|&k| !bit(&RAW_DOWN, k)) {
                    if let Some((l, tx)) = cap.take() {
                        let _ = tx.send(l);
                    }
                }
                return;
            }
        }
    }

    let talk = TALK.load(Ordering::Relaxed);
    let paste = PASTE.load(Ordering::Relaxed);
    if !down {
        if TALK_ACTIVE.load(Ordering::Relaxed) && packed_contains(talk, vk) {
            TALK_ACTIVE.store(false, Ordering::Relaxed);
            send(Key::TalkUp);
        }
        return;
    }

    sync_stale_down(&RAW_DOWN, vk, talk);
    if vk == VK_ENTER {
        ENTER_AT.store(now as u32, Ordering::Relaxed);
    }
    if vk == VK_ESC && BUSY.load(Ordering::Relaxed) {
        send(Key::Esc);
        return;
    }
    if packed_complete(talk, vk, &RAW_DOWN) && !TALK_ACTIVE.load(Ordering::Relaxed) {
        if now.saturating_sub(LAST_TALK_FIRE_MS.load(Ordering::Relaxed)) >= 150 {
            LAST_TALK_FIRE_MS.store(now, Ordering::Relaxed);
            TALK_ACTIVE.store(true, Ordering::Relaxed);
            TALK_OTHER.store(false, Ordering::Relaxed);
            if packed_has_alt(talk) {
                swallow_alt_menu_if_held();
            }
            send(Key::TalkDown);
        }
    } else if packed_complete(paste, vk, &RAW_DOWN) {
        if now.saturating_sub(LAST_PASTE_FIRE_MS.load(Ordering::Relaxed)) >= 150 {
            LAST_PASTE_FIRE_MS.store(now, Ordering::Relaxed);
            if packed_has_alt(paste) {
                swallow_alt_menu_if_held();
            }
            send(Key::PasteLast);
        }
    }
}

/// RegisterHotKey 内核回调：主要在高权限管理员窗口前台时（WH_KEYBOARD_LL 与 Raw Input 被 UIPI 拦截）兜底唤起。
unsafe fn handle_wm_hotkey(id: i32) {
    if CAPTURING.load(Ordering::Relaxed) {
        return;
    }
    let now = now_ms();
    match id {
        HOTKEY_ID_TALK => {
            if now.saturating_sub(LAST_TALK_FIRE_MS.load(Ordering::Relaxed)) < 200 {
                return;
            }
            let talk = TALK.load(Ordering::Relaxed);
            if !side_modifiers_compatible(talk) {
                return;
            }
            LAST_TALK_FIRE_MS.store(now, Ordering::Relaxed);
            TALK_ACTIVE.store(true, Ordering::Relaxed);
            TALK_OTHER.store(false, Ordering::Relaxed);
            if packed_has_alt(talk) {
                swallow_alt_menu_if_held();
            }
            send(Key::TalkDown);
            // 若用户处在按住说话模式且在高权限窗口里触发，后台短轮询物理松键，避免永远收不到 TalkUp。
            std::thread::spawn(move || {
                loop {
                    std::thread::sleep(Duration::from_millis(25));
                    if !TALK_ACTIVE.load(Ordering::Relaxed) {
                        break;
                    }
                    let mut all_held = true;
                    let mut x = talk;
                    while x != 0 {
                        let k = (x & 0xFF) as u32;
                        x >>= 8;
                        if k != 0 && (GetAsyncKeyState(k as i32) as u16 & 0x8000) == 0 {
                            all_held = false;
                            break;
                        }
                    }
                    if !all_held {
                        if TALK_ACTIVE.swap(false, Ordering::Relaxed) {
                            send(Key::TalkUp);
                        }
                        break;
                    }
                }
            });
        }
        HOTKEY_ID_PASTE => {
            if now.saturating_sub(LAST_PASTE_FIRE_MS.load(Ordering::Relaxed)) < 200 {
                return;
            }
            let paste = PASTE.load(Ordering::Relaxed);
            if !side_modifiers_compatible(paste) {
                return;
            }
            LAST_PASTE_FIRE_MS.store(now, Ordering::Relaxed);
            if packed_has_alt(paste) {
                swallow_alt_menu_if_held();
            }
            send(Key::PasteLast);
        }
        _ => {}
    }
}

unsafe extern "system" fn msg_wnd_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_INPUT => {
            let _ = std::panic::catch_unwind(|| handle_raw_input(lparam));
            LRESULT(0)
        }
        WM_HOTKEY => {
            let _ = std::panic::catch_unwind(|| handle_wm_hotkey(wparam.0 as i32));
            LRESULT(0)
        }
        WM_APP_MOUSE => {
            sync_mouse(hwnd);
            LRESULT(0)
        }
        WM_APP_REBIND | WM_APP_CAPTURE_STATE => {
            sync_reg_hotkeys(hwnd);
            LRESULT(0)
        }
        WM_APP_SUPPRESS_ALT => {
            swallow_alt_menu_if_held();
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

/// 在独立线程中同时启动 WH_KEYBOARD_LL + Raw Input (RIDEV_INPUTSINK) + RegisterHotKey。
pub fn start_hotkey(sink: impl Fn(Key) + Send + Sync + 'static) {
    let _ = EPOCH.get_or_init(Instant::now);
    let _ = SINK.set(Box::new(sink));
    std::thread::Builder::new()
        .name("keyboard-hook".into())
        .spawn(|| unsafe {
            let hmod = GetModuleHandleW(None).ok().map(|m| m.into());
            let cls = w!("ValleyHotkeySink");
            let wc = WNDCLASSW {
                lpfnWndProc: Some(msg_wnd_proc),
                hInstance: hmod.unwrap_or_default(),
                lpszClassName: cls,
                ..Default::default()
            };
            let _ = RegisterClassW(&wc);
            let hwnd = CreateWindowExW(
                Default::default(),
                cls,
                w!(""),
                Default::default(),
                0,
                0,
                0,
                0,
                Some(HWND_MESSAGE),
                None,
                hmod,
                None,
            )
            .ok();

            if let Some(h) = hwnd {
                MSG_HWND.store(h.0 as isize, Ordering::SeqCst);
                let rid = RAWINPUTDEVICE {
                    usUsagePage: 0x01, // Generic Desktop Controls
                    usUsage: 0x06,     // Keyboard
                    dwFlags: RIDEV_INPUTSINK,
                    hwndTarget: h,
                };
                if let Err(e) = RegisterRawInputDevices(&[rid], std::mem::size_of::<RAWINPUTDEVICE>() as u32) {
                    eprintln!("Raw Input 键盘监控注册失败：{e}");
                }
                sync_reg_hotkeys(h);
                if SHAKE_ENABLED.load(Ordering::Acquire) || SELECTION_ENABLED.load(Ordering::Acquire) { sync_mouse(h); }
            }

            let hook = install_ll_hook();
            let _ = HOOK_STATE.set(Mutex::new(HookThreadState {
                hook,
                last_reinstall: Instant::now(),
            }));

            let mut msg = MSG::default();
            while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }

            if let Some(h) = hwnd {
                let _ = UnregisterHotKey(Some(h), HOTKEY_ID_TALK);
                let _ = UnregisterHotKey(Some(h), HOTKEY_ID_PASTE);
            }
            if let Some(cell) = HOOK_STATE.get() {
                if let Ok(mut st) = cell.lock() {
                    if st.hook != 0 {
                        let _ = UnhookWindowsHookEx(HHOOK(st.hook as _));
                        st.hook = 0;
                    }
                }
            }
        })
        .expect("hook thread");
}

unsafe extern "system" fn kbd_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 && std::panic::catch_unwind(|| on_key(wparam, lparam)).unwrap_or(false) {
        return LRESULT(1); // 吞掉：不再传给前台程序
    }
    CallNextHookEx(None, code, wparam, lparam)
}

#[inline]
fn send(k: Key) {
    match k {
        Key::TalkDown => trace_key(now_ms(), 0x100, true, None),
        Key::TalkUp => trace_key(now_ms(), 0x101, true, None),
        Key::TalkAbort => trace_key(now_ms(), 0x102, true, None),
        _ => {}
    }
    if let Some(s) = SINK.get() {
        s(k);
    }
}

/// 返回 true 表示这个按键事件归山谷，不传下去。
/// 硬约束：零堆分配、不调 SendInput、不碰 UI 自动化，确保永远远低于 200ms LowLevelHooksTimeout。
unsafe fn on_key(wparam: WPARAM, lparam: LPARAM) -> bool {
    let kb = &*(lparam.0 as *const KBDLLHOOKSTRUCT);
    let now = now_ms();
    LAST_HOOK_MS.store(now, Ordering::Relaxed);
    if kb.flags.0 & LLKHF_INJECTED.0 != 0 && kb.dwExtraInfo == OURS {
        return false;
    }
    let msg = wparam.0 as u32;
    let down = kb.flags.0 & LLKHF_UP.0 == 0 && (msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN);
    let vk = kb.vkCode & 0xFF;
    let injected = kb.flags.0 & LLKHF_INJECTED.0 != 0;
    if is_modifier(vk) || is_dummy(vk) || packed_contains(TALK.load(Ordering::Relaxed), vk) {
        trace_key(now, vk, down, injected.then_some(kb.dwExtraInfo));
    }
    // Typeless 跟录的那次粘贴：吞掉第一次注入的 Ctrl+V，之后只再留 0.8 秒吃掉它的抬键，免得误伤别的程序。
    if injected && vk == VK_V.0 as u32 && now < FOREIGN_PASTE_UNTIL.load(Ordering::Relaxed)
        && GetAsyncKeyState(VK_CONTROL.0 as i32) < 0 {
        if down { FOREIGN_PASTE_UNTIL.fetch_min(now + 800, Ordering::Relaxed); }
        trace_key(now, vk, down, Some(kb.dwExtraInfo));
        return true;
    }
    // 录新快捷键：所有按键都吞掉，等这组键全部松开再交出去。
    if CAPTURING.load(Ordering::Relaxed) {
        if let Ok(mut cap) = CAPTURE.try_lock() {
            if let Some((list, _)) = cap.as_mut() {
                set_bit(&DOWN, vk, down);
                if down && !list.contains(&vk) {
                    list.push(vk);
                }
                if !down && !list.is_empty() && list.iter().all(|&k| !bit(&DOWN, k)) {
                    if let Some((l, tx)) = cap.take() {
                        let _ = tx.send(l);
                    }
                }
                return true;
            }
        }
    }

    let talk = TALK.load(Ordering::Relaxed);
    let paste = PASTE.load(Ordering::Relaxed);

    if !down {
        if SELECTION_ENABLED.load(Ordering::Relaxed) && !BUSY.load(Ordering::Relaxed)
            && ((vk == 0x41 && GetAsyncKeyState(VK_CONTROL.0 as i32) < 0)
                || ((0x21..=0x28).contains(&vk) && GetAsyncKeyState(VK_SHIFT.0 as i32) < 0)) {
            RECENT_SELECTION.store(true, Ordering::Relaxed);
            send(Key::Selected(foreground()));
        }
        set_bit(&DOWN, vk, false);
        if TALK_ACTIVE.load(Ordering::Relaxed) && packed_contains(talk, vk) {
            TALK_ACTIVE.store(false, Ordering::Relaxed);
            send(Key::TalkUp);
        }
        if bit(&SWALLOWED, vk) {
            set_bit(&SWALLOWED, vk, false);
            return true;
        }
        return false;
    }

    if !is_modifier(vk) && !packed_contains(talk, vk) && !BUSY.load(Ordering::Relaxed) {
        forget_gesture();
    }
    if bit(&DOWN, vk) {
        return bit(&SWALLOWED, vk);
    }
    set_bit(&DOWN, vk, true);
    sync_stale_down(&DOWN, vk, talk);

    if vk == VK_ENTER {
        ENTER_AT.store(now as u32, Ordering::Relaxed);
    }
    if vk == VK_ESC && BUSY.load(Ordering::Relaxed) {
        send(Key::Esc);
        set_bit(&SWALLOWED, vk, true);
        return true;
    }
    // 防菜单栏的空键（0xFC、0xE8、0xFF）不算按了别的键：Typeless 认出 Ctrl+Alt 后会自己发一个 0xFC，
    // 你还按着时它落在中间，点按模式下会把刚开的录音当误触取消（2026-12-15 日志：外来 0xFC）。
    if TALK_ACTIVE.load(Ordering::Relaxed) && !packed_contains(talk, vk) && !is_dummy(vk) && !TALK_OTHER.swap(true, Ordering::Relaxed) {
        send(Key::TalkAbort);
    }

    let fire = |k: Key, has_alt: bool| {
        if has_alt {
            // 立刻投递到消息窗口在钩子返回后 <1ms 发出 0xE8，在松开 Alt 前彻底阻断菜单栏激活。
            post_msg(WM_APP_SUPPRESS_ALT, 0);
        }
        send(k);
        if !is_modifier(vk) {
            set_bit(&SWALLOWED, vk, true);
            return true;
        }
        false
    };

    if packed_complete(talk, vk, &DOWN) && !TALK_ACTIVE.load(Ordering::Relaxed) {
        LAST_TALK_FIRE_MS.store(now, Ordering::Relaxed);
        TALK_ACTIVE.store(true, Ordering::Relaxed);
        TALK_OTHER.store(false, Ordering::Relaxed);
        if SHARED_TALK.load(Ordering::Relaxed) {
            send(Key::TalkDown);
            return false;
        }
        return fire(Key::TalkDown, packed_has_alt(talk));
    }
    if packed_complete(paste, vk, &DOWN) {
        LAST_PASTE_FIRE_MS.store(now, Ordering::Relaxed);
        return fire(Key::PasteLast, packed_has_alt(paste));
    }
    false
}

fn key(vk: VIRTUAL_KEY, up: bool) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                wScan: 0,
                dwFlags: if up { KEYEVENTF_KEYUP } else { KEYBD_EVENT_FLAGS(0) },
                time: 0,
                dwExtraInfo: OURS,
            },
        },
    }
}

/// 仅当 Alt 仍按着时插入无用途按键（0xE8），防止松开 Alt 时前台窗口激活菜单栏。
pub fn swallow_alt_menu_if_held() {
    unsafe {
        if (GetAsyncKeyState(VK_MENU.0 as i32) as u16 & 0x8000) != 0 {
            let vk = VIRTUAL_KEY(0xE8);
            SendInput(&[key(vk, false), key(vk, true)], std::mem::size_of::<INPUT>() as i32);
        }
    }
}

/// 兼容旧调用点。
pub fn swallow_alt_menu() {
    swallow_alt_menu_if_held();
}

pub fn foreground() -> isize {
    unsafe { GetForegroundWindow().0 as isize }
}

/// 只在本应用的浮层意外成为前台时归还焦点。绝不抢回用户主动切换的窗口。
pub(crate) fn return_overlay_focus(target: isize) {
    let overlay = ORB_HWND.load(Ordering::Acquire);
    if overlay != 0 && target != 0 && target != overlay && foreground() == overlay {
        unsafe { let _ = windows::Win32::UI::WindowsAndMessaging::SetForegroundWindow(HWND(target as _)); }
    }
}

/// 系统剪贴板变更序号（O(1) 无锁），用于判断粘贴后用户是否又复制了新内容。
pub fn clipboard_seq() -> u32 {
    unsafe { GetClipboardSequenceNumber() }
}

/// 等用户松开所有修饰键再粘贴，否则 Ctrl+V 会变成 Ctrl+Alt+V。最多等 1.5 秒。
pub fn wait_modifiers_released() -> bool {
    let start = Instant::now();
    let held = || unsafe {
        [VK_CONTROL, VK_MENU, VK_SHIFT, VK_LWIN, VK_RWIN]
            .iter()
            .any(|vk| GetAsyncKeyState(vk.0 as i32) as u16 & 0x8000 != 0)
    };
    while held() {
        if start.elapsed() > Duration::from_millis(1500) {
            return false;
        }
        std::thread::sleep(Duration::from_millis(8));
    }
    true
}

pub fn send_paste() -> bool {
    unsafe {
        SendInput(
            &[key(VK_CONTROL, false), key(VK_V, false), key(VK_V, true), key(VK_CONTROL, true)],
            std::mem::size_of::<INPUT>() as i32,
        ) == 4
    }
}

// ------------------------------------------------------------------ 窗口和进程

/// 胶囊窗口：不抢焦点、不进 Alt+Tab、始终置顶。
// WebView 的子窗口也会把 WM_MOUSEACTIVATE 转给顶层。吃掉激活请求，保留鼠标事件。
unsafe extern "system" fn capsule_proc(h: HWND, msg: u32, w: WPARAM, l: LPARAM, _: usize, _: usize) -> LRESULT {
    use windows::Win32::UI::WindowsAndMessaging::{MA_NOACTIVATE, WM_MOUSEACTIVATE};
    if msg == WM_MOUSEACTIVATE { return LRESULT(MA_NOACTIVATE as isize); }
    windows::Win32::UI::Shell::DefSubclassProc(h, msg, w, l)
}

pub fn make_capsule(hwnd: isize) {
    ORB_HWND.store(hwnd, Ordering::Relaxed);
    unsafe {
        let h = HWND(hwnd as _);
        let _ = windows::Win32::UI::Shell::SetWindowSubclass(h, Some(capsule_proc), 1, 0);
        let ex = GetWindowLongPtrW(h, GWL_EXSTYLE);
        SetWindowLongPtrW(
            h,
            GWL_EXSTYLE,
            ex | (WS_EX_NOACTIVATE.0 | WS_EX_TOOLWINDOW.0 | WS_EX_TOPMOST.0) as isize,
        );
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Placement {
    Bottom,
    Center,
    Resize,
    Stay,
    NearOverlay,
    Drag(f64, f64),
}

fn midpoint(low: i32, high: i32) -> i32 {
    low + (high - low) / 2
}

fn axis_position(center: i32, size: i32, low: i32, high: i32) -> i32 {
    (center - size / 2).clamp(low, (high - size).max(low))
}

pub(crate) fn show_capsule(hwnd: isize, near: isize, logical_w: f64, logical_h: f64, fallback_scale: f64, place: Placement) {
    if place == Placement::Stay { return; }
    unsafe {
        let h = HWND(hwnd as _);
        let mut pt = POINT::default();
        // 保留收起前的实际中心，靠屏幕边缘展开产生的钳位不累计到下一次收起。
        thread_local! { static CENTER: std::cell::Cell<POINT> = const { std::cell::Cell::new(POINT { x: 0, y: 0 }) }; }
        if place == Placement::Resize {
            pt = CENTER.with(|p| p.get());
        } else if place == Placement::NearOverlay {
            let mut rect = Default::default();
            if GetWindowRect(h, &mut rect).is_err() { return; }
            pt.x = (rect.left + rect.right) / 2;
            pt.y = (rect.top + rect.bottom) / 2;
        } else if matches!(place, Placement::Drag(..)) {
            // 鼠标松开后收到的延迟帧不能再把浮层带到新指针位置。
            if GetAsyncKeyState(1) >= 0 || GetCursorPos(&mut pt).is_err() { return; }
        }
        let mon = if matches!(place, Placement::Bottom | Placement::Center) && near != 0 {
            MonitorFromWindow(HWND(near as _), MONITOR_DEFAULTTONEAREST)
        } else {
            MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST)
        };
        let mut dpi_x = 0u32;
        let mut dpi_y = 0u32;
        let scale = if GetDpiForMonitor(mon, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y).is_ok() && dpi_x > 0 {
            dpi_x as f64 / 96.0
        } else {
            fallback_scale.max(1.0)
        };
        let w = (logical_w * scale).round() as i32;
        let ht = (logical_h * scale).round() as i32;
        let mut mi = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if !GetMonitorInfoW(mon, &mut mi).as_bool() { return; }
        let wa = mi.rcWork;
        // 首次呼出按前台窗口所在屏幕的屏幕矩形居中，只有用户拖动才读取鼠标。
        if place == Placement::Center {
            let r = mi.rcMonitor;
            pt.x = midpoint(r.left, r.right);
            pt.y = midpoint(r.top, r.bottom);
        } else if let Placement::Drag(dx, dy) = place {
            pt.x -= (dx * scale).round() as i32;
            pt.y -= (dy * scale).round() as i32;
        }
        let (x, y) = if place == Placement::Bottom {
            (midpoint(wa.left, wa.right) - w / 2, wa.bottom - ht - (2.0 * scale).round() as i32)
        } else {
            (axis_position(pt.x, w, wa.left, wa.right), axis_position(pt.y, ht, wa.top, wa.bottom))
        };
        if place != Placement::Resize {
            CENTER.with(|p| p.set(POINT { x: x + w / 2, y: y + ht / 2 }));
        }
        if matches!(place, Placement::Drag(..) | Placement::Resize) {
            let _ = SetWindowPos(h, Some(HWND_TOPMOST), x, y, w, ht, SWP_NOACTIVATE);
            return;
        }
        let ex = GetWindowLongPtrW(h, GWL_EXSTYLE);
        let want = ex | (WS_EX_NOACTIVATE.0 | WS_EX_TOOLWINDOW.0 | WS_EX_TOPMOST.0) as isize;
        if ex != want {
            SetWindowLongPtrW(h, GWL_EXSTYLE, want);
        }
        let _ = SetWindowPos(h, Some(HWND_TOPMOST), x, y, w, ht, SWP_NOACTIVATE | SWP_SHOWWINDOW);
        let _ = ShowWindow(h, SW_SHOWNOACTIVATE);
    }
}

pub fn hide_capsule(hwnd: isize) {
    unsafe {
        let _ = ShowWindow(HWND(hwnd as _), SW_HIDE);
    }
}

pub(crate) fn class_name(hwnd: isize) -> String {
    let mut buf = [0u16; 128];
    let n = unsafe { GetClassNameW(HWND(hwnd as _), &mut buf) };
    String::from_utf16_lossy(&buf[..n.max(0) as usize])
}

/// 前台窗口所属程序的文件名，比如 `chrome.exe`。
pub fn exe_name(hwnd: isize) -> String {
    unsafe {
        let mut pid = 0u32;
        GetWindowThreadProcessId(HWND(hwnd as _), Some(&mut pid));
        let Ok(h) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
            return String::new();
        };
        let mut buf = [0u16; 520];
        let mut n = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut n).is_ok();
        let _ = CloseHandle(h);
        if !ok {
            return String::new();
        }
        let full = String::from_utf16_lossy(&buf[..n as usize]);
        full.rsplit('\\').next().unwrap_or("").to_string()
    }
}

/// 把子进程（推理进程、llama-server）放进作业对象：山谷不论怎么退出，系统都会顺手结束它们，不留显存泄漏。
pub fn kill_with_us(child: &std::process::Child) {
    use std::os::windows::io::AsRawHandle;
    static JOB: OnceLock<usize> = OnceLock::new();
    let job = *JOB.get_or_init(|| unsafe {
        let Ok(job) = CreateJobObjectW(None, None) else { return 0 };
        let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        let _ = SetInformationJobObject(
            job,
            JobObjectExtendedLimitInformation,
            &info as *const _ as *const _,
            std::mem::size_of_val(&info) as u32,
        );
        job.0 as usize
    });
    if job != 0 {
        unsafe {
            let _ = AssignProcessToJobObject(HANDLE(job as _), HANDLE(child.as_raw_handle() as _));
        }
    }
}

// ------------------------------------------------------------------ 焦点控件（UI 自动化）

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Focus {
    /// 明确是能打字的地方：粘贴，事后后台还原剪贴板。
    Editable,
    /// 密码框：不写入。
    Password,
    /// 明确不能打字（桌面、文件列表、按钮、没点进输入框的网页）：不粘贴，文字留在剪贴板。
    NotEditable,
    /// 说不准（终端、自绘界面、读不到）：照样粘贴，但文字也留在剪贴板，丢不了。
    Unknown,
}

/// 每个线程一份：UI 自动化的 COM 对象不跨线程用。
pub struct Uia(IUIAutomation);

impl Uia {
    pub fn new() -> Option<Self> {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            let uia = CoCreateInstance::<_, IUIAutomation>(&CUIAutomation8, None, CLSCTX_INPROC_SERVER)
                .or_else(|_| CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER)).ok()?;
            if let Ok(options) = uia.cast::<IUIAutomation2>() {
                let _ = options.SetConnectionTimeout(300);
                let _ = options.SetTransactionTimeout(350);
            }
            Some(Uia(uia))
        }
    }

    pub fn focused(&self) -> Option<IUIAutomationElement> {
        unsafe { self.0.GetFocusedElement().ok() }
    }

    /// 同一个快照规则用于提示、启动、提交。网页根 Document 不能证明用户在编辑。
    pub(crate) fn selection(&self, window: isize) -> Result<Option<Selection>, &'static str> {
        if window == 0 { return Ok(None); }
        if foreground() != window { return Err("焦点已变化"); }
        let Some(focused) = self.focused() else { return Ok(None) };
        let Some(field) = field_id(&focused) else { return Ok(None) };
        unsafe {
            let kind = focused.CurrentControlType().unwrap_or_default();
            let edit = kind == UIA_EditControlTypeId;
            let document = kind == UIA_DocumentControlTypeId;
            if (!edit && !document) || !focused.CurrentIsEnabled().is_ok_and(|v| v.as_bool())
                || !focused.CurrentHasKeyboardFocus().is_ok_and(|v| v.as_bool()) { return Ok(None); }
            let web = class_name(window).starts_with("Chrome_WidgetWin") ||
                focused.CurrentFrameworkId().is_ok_and(|id| id.to_string().eq_ignore_ascii_case("chrome"));
            if document && web { return Ok(None); }
            let value_writable = focused.GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId)
                .ok().map(|v| v.CurrentIsReadOnly().is_ok_and(|b| !b.as_bool()));
            if value_writable == Some(false) { return Ok(None); }
            let mut element = focused.clone();
            let walker = self.0.RawViewWalker().ok();
            let start = Instant::now();
            for depth in 0..=8 {
                if foreground() != window { return Err("焦点已变化"); }
                if depth != 0 {
                    if !edit || start.elapsed() >= Duration::from_millis(160) { break; }
                    let Some(parent) = walker.as_ref().and_then(|w| w.GetParentElement(&element).ok()) else { break };
                    element = parent;
                    let kind = element.CurrentControlType().unwrap_or_default();
                    if kind == UIA_WindowControlTypeId { break; }
                    if kind != UIA_DocumentControlTypeId && kind != UIA_EditControlTypeId { continue; }
                }
                let Ok(pattern) = element.GetCurrentPatternAs::<IUIAutomationTextPattern>(UIA_TextPatternId) else { continue };
                let Ok(ranges) = pattern.GetSelection() else { continue };
                match ranges.Length().unwrap_or(0) {
                    0 => continue,
                    1 => (),
                    _ => return Err("请只选中一段文字"),
                }
                let Ok(range) = ranges.GetElement(0) else { continue };
                // Chromium 有时只在上级文档提供选区，必须证明两端均在焦点输入框内。
                if depth != 0 {
                    let Ok(bounds) = pattern.RangeFromChild(&focused) else { continue };
                    let (a, b) = (TextPatternRangeEndpoint_Start, TextPatternRangeEndpoint_End);
                    if !range.CompareEndpoints(a, &bounds, a).is_ok_and(|x| x >= 0)
                        || !range.CompareEndpoints(b, &bounds, b).is_ok_and(|x| x <= 0) { continue; }
                }
                let range_writable = range.GetAttributeValue(UIA_IsReadOnlyAttributeId).ok()
                    .and_then(|v| bool::try_from(&v).ok()).map(|ro| !ro);
                if !can_rewrite(edit, document && !web, value_writable, range_writable) { continue; }
                let Ok(value) = range.GetText(4097) else { continue };
                if value.len() > 4096 { return Err("选区过长，请分段改写"); }
                let text = value.to_string();
                if text.trim().is_empty() { continue; }
                if foreground() != window || self.field_id().as_ref() != Some(&field) { return Err("焦点已变化"); }
                return Ok(Some(Selection { window, field, range, text }));
            }
            Ok(None)
        }
    }

    /// 只从按键时的窗口向下走。编辑器只取可见范围，不读 Value 和整个 DocumentRange。
    /// 屏幕取词用的连接放宽超时：大的 Chromium 页面一次取全树要几百毫秒，跟输入框打交道的 350 ms 不够。
    pub(crate) fn relax_timeouts(&self) {
        if let Ok(options) = self.0.cast::<IUIAutomation2>() {
            unsafe {
                let _ = options.SetConnectionTimeout(1000);
                let _ = options.SetTransactionTimeout(2000);
            }
        }
    }

    /// 读前台窗口的字，照 Typeless 的 ContextHelper.dll 做（2026-12-15 用 REA 拆过它的
    /// getFocusedVisibleTextAsync / getFocusedElementRelatedContentAsync，参数 10000 字、光标前后各 1000 字）：
    /// 标题、输入框光标前后的字、窗口里看得见的字。密码框和非前台窗口一律不读。
    pub(crate) fn screen_text(&self, window: isize, deadline: Instant) -> Option<ScreenText> {
        if window == 0 || foreground() != window
            || matches!(class_name(window).as_str(), "Progman" | "WorkerW" | "Shell_TrayWnd" | "Shell_SecondaryTrayWnd")
        { return None; }
        unsafe {
            let focused = self.focused()?;
            if focused.CurrentIsPassword().ok()?.as_bool() { return None; }
            let root = self.0.ElementFromHandle(HWND(window as _)).ok()?;
            if root.CurrentIsPassword().ok()?.as_bool() { return None; }
            let mut out = ScreenText {
                title: root.CurrentName().map(|b| b.to_string()).unwrap_or_default().chars().take(200).collect(),
                ..Default::default()
            };
            (out.before, out.after) = around_caret(&focused, 1000, 1000);
            let bounds = root.CurrentBoundingRectangle().ok()?;
            // 1. 光标往上几层里的文档 / 编辑框：Chromium 打开无障碍后整页正文在 Document 的可见范围里。
            if let Ok(walker) = self.0.RawViewWalker() {
                let mut el = focused.clone();
                for _ in 0..12 {
                    if Instant::now() >= deadline || out.visible.len() >= VISIBLE_MAX { break; }
                    let kind = el.CurrentControlType().unwrap_or_default();
                    if kind == UIA_WindowControlTypeId { break; }
                    if kind == UIA_EditControlTypeId || kind == UIA_DocumentControlTypeId {
                        append_visible_ranges(&el, &mut out.visible, deadline);
                    }
                    let Ok(parent) = walker.GetParentElement(&el) else { break };
                    el = parent;
                }
            }
            // 2. 窗口里别的文档（聊天软件的消息区和输入框常是两个 Document，2026-12-15 Claude 桌面端实测正文在另一个里）。
            if out.visible.len() < VISIBLE_MAX && Instant::now() < deadline {
                if let Ok(cond) = self.0.CreatePropertyCondition(UIA_ControlTypePropertyId,
                    &windows::Win32::System::Variant::VARIANT::from(UIA_DocumentControlTypeId.0)) {
                    if let Ok(docs) = root.FindAll(TreeScope_Descendants, &cond) {
                        for i in 0..docs.Length().unwrap_or(0).min(16) {
                            if Instant::now() >= deadline || out.visible.len() >= VISIBLE_MAX { break; }
                            if let Ok(doc) = docs.GetElement(i) {
                                if doc.CurrentIsOffscreen().is_ok_and(|b| !b.as_bool()) {
                                    append_visible_ranges(&doc, &mut out.visible, deadline);
                                }
                            }
                        }
                    }
                }
            }
            // 3. 还不够就一次取全窗口看得见的文字节点（一次跨进程调用，名字一起缓存回来）。
            if out.visible.chars().count() < 1500 && Instant::now() < deadline {
                append_visible_names(&self.0, &root, bounds, &mut out.visible, deadline);
            }
            if foreground() != window || self.focused()?.CurrentIsPassword().ok()?.as_bool() { return None; }
            Some(out)
        }
    }

    /// 判断前台窗口里有焦点的控件能不能打字。第二个返回值写进日志，方便以后按应用调规则。
    pub fn probe(&self, fg: isize) -> (Focus, String) {
        if fg == 0 {
            return (Focus::NotEditable, "no-fg".into());
        }
        let cls = class_name(fg);
        if matches!(cls.as_str(), "Progman" | "WorkerW" | "Shell_TrayWnd" | "Shell_SecondaryTrayWnd") {
            return (Focus::NotEditable, format!("desktop:{cls}"));
        }
        let Some(el) = self.focused() else {
            return (Focus::Unknown, "no-focus".into());
        };
        // Chrome 的整页 Document 可能暴露 TextPattern，不能据此把网页当输入框。
        if cls.starts_with("Chrome_WidgetWin")
            && unsafe { el.CurrentControlType().ok() } == Some(UIA_DocumentControlTypeId) {
            return (Focus::NotEditable, "web-document".into());
        }
        classify(&el)
    }
}

/// 一次屏幕取词的结果。只在内存里用，不写盘、不进诊断（诊断只记字数和用时）。
#[derive(Default, Debug, Clone)]
pub(crate) struct ScreenText {
    pub title: String,
    pub before: String,
    pub after: String,
    pub visible: String,
}

const VISIBLE_MAX: usize = 30_000; // 字节，约 10000 个汉字，和 Typeless 的 10000 字一致

/// Chromium / Electron 默认不建完整的无障碍树，要先像读屏软件那样「打个招呼」。
/// 做法照 Typeless 的 setFocusedWindowEnhancedUserInterface：发 WM_GETOBJECT(lParam=1)，等最多 100 ms，
/// 再发 EVENT_SYSTEM_ALERT。返回 true 表示这个窗口是第一次打招呼，树要等一会儿才建好。
pub(crate) fn wake_accessibility(window: isize) -> bool {
    use windows::Win32::UI::WindowsAndMessaging::{SendMessageTimeoutW, EVENT_SYSTEM_ALERT, OBJID_CLIENT, SMTO_ABORTIFHUNG, WM_GETOBJECT};
    static WOKEN: Mutex<Vec<isize>> = Mutex::new(Vec::new());
    if window == 0 { return false; }
    let first = {
        let mut woken = WOKEN.lock().unwrap();
        if woken.contains(&window) { false } else {
            if woken.len() >= 64 { woken.remove(0); }
            woken.push(window);
            true
        }
    };
    unsafe {
        let hwnd = HWND(window as _);
        let mut result = 0usize;
        let _ = SendMessageTimeoutW(hwnd, WM_GETOBJECT, WPARAM(0), LPARAM(1), SMTO_ABORTIFHUNG, 100, Some(&mut result));
        NotifyWinEvent(EVENT_SYSTEM_ALERT, hwnd, OBJID_CLIENT.0, 1);
    }
    first
}

/// 输入框光标前后各取若干字（Typeless 取 1000 / 1000）。没有光标或不支持 TextPattern 的返回空。
unsafe fn around_caret(el: &IUIAutomationElement, before: i32, after: i32) -> (String, String) {
    let Ok(pattern) = el.GetCurrentPatternAs::<IUIAutomationTextPattern>(UIA_TextPatternId) else { return Default::default() };
    let Some(caret) = pattern.GetSelection().ok().and_then(|s| s.GetElement(0).ok()) else { return Default::default() };
    let take = |start_side: bool| -> String {
        let Ok(r) = caret.Clone() else { return String::new() };
        let n = if start_side { before } else { after };
        let ok = if start_side {
            r.MoveEndpointByRange(TextPatternRangeEndpoint_End, &caret, TextPatternRangeEndpoint_Start).is_ok()
                && r.MoveEndpointByUnit(TextPatternRangeEndpoint_Start, TextUnit_Character, -n).is_ok()
        } else {
            r.MoveEndpointByRange(TextPatternRangeEndpoint_Start, &caret, TextPatternRangeEndpoint_End).is_ok()
                && r.MoveEndpointByUnit(TextPatternRangeEndpoint_End, TextUnit_Character, n).is_ok()
        };
        if !ok { return String::new(); }
        r.GetText(n * 2).map(|b| b.to_string()).unwrap_or_default()
    };
    (take(true), take(false))
}

unsafe fn append_visible_ranges(el: &IUIAutomationElement, text: &mut String, deadline: Instant) {
    let Ok(ranges) = el.GetCurrentPatternAs::<IUIAutomationTextPattern>(UIA_TextPatternId)
        .and_then(|p| p.GetVisibleRanges()) else { return };
    for i in 0..ranges.Length().unwrap_or(0).min(64) {
        if Instant::now() >= deadline || text.len() >= VISIBLE_MAX { break; }
        if let Ok(part) = ranges.GetElement(i).and_then(|r| r.GetText(8000)) {
            let part = part.to_string();
            if !part.trim().is_empty() && !text.contains(&part) {
                text.push('\n');
                text.push_str(&part);
            }
        }
    }
}

/// 一次 FindAll 取窗口里所有不在屏幕外的文字类节点，名字随缓存一起回来，不逐个跨进程。
unsafe fn append_visible_names(uia: &IUIAutomation, root: &IUIAutomationElement, bounds: windows::Win32::Foundation::RECT, text: &mut String, deadline: Instant) {
    let Ok(cache) = uia.CreateCacheRequest() else { return };
    for id in [UIA_NamePropertyId, UIA_ControlTypePropertyId, UIA_IsPasswordPropertyId, UIA_BoundingRectanglePropertyId] {
        if cache.AddProperty(id).is_err() { return; }
    }
    let Ok(onscreen) = uia.CreatePropertyCondition(UIA_IsOffscreenPropertyId, &windows::Win32::System::Variant::VARIANT::from(false)) else { return };
    let mut kinds = Vec::new();
    for kind in [UIA_TextControlTypeId, UIA_HyperlinkControlTypeId, UIA_ListItemControlTypeId, UIA_DataItemControlTypeId,
                 UIA_TreeItemControlTypeId, UIA_TabItemControlTypeId, UIA_HeaderItemControlTypeId, UIA_EditControlTypeId,
                 UIA_ButtonControlTypeId, UIA_MenuItemControlTypeId] {
        if let Ok(c) = uia.CreatePropertyCondition(UIA_ControlTypePropertyId, &windows::Win32::System::Variant::VARIANT::from(kind.0)) { kinds.push(Some(c)); }
    }
    let Ok(any_kind) = uia.CreateOrConditionFromNativeArray(&kinds) else { return };
    let Ok(cond) = uia.CreateAndCondition(&onscreen, &any_kind) else { return };
    let Ok(found) = root.FindAllBuildCache(TreeScope_Descendants, &cond, &cache) else { return };
    let mut last = String::new();
    for i in 0..found.Length().unwrap_or(0).min(4000) {
        if text.len() >= VISIBLE_MAX || (i % 200 == 0 && Instant::now() >= deadline) { break; }
        let Ok(el) = found.GetElement(i) else { continue };
        if el.CachedIsPassword().is_ok_and(|b| b.as_bool()) { continue; }
        let inside = el.CachedBoundingRectangle().is_ok_and(|r| {
            r.left.max(bounds.left) < r.right.min(bounds.right) && r.top.max(bounds.top) < r.bottom.min(bounds.bottom)
        });
        if !inside { continue; }
        let Ok(name) = el.CachedName() else { continue };
        let name: String = name.to_string().chars().take(1000).collect();
        let name = name.trim();
        if name.is_empty() || name == last || last.contains(name) { continue; }
        text.push('\n');
        text.push_str(name);
        last = name.to_owned();
    }
}

fn can_rewrite(edit: bool, native_document: bool, value: Option<bool>, range: Option<bool>) -> bool {
    (edit || native_document) && value != Some(false) && range != Some(false)
        && (range == Some(true) || (edit && value == Some(true)))
}

pub(crate) struct Selection {
    pub text: String,
    window: isize,
    field: Vec<i32>,
    range: IUIAutomationTextRange,
}

impl Selection {
    pub fn valid_target(&self, uia: &Uia) -> bool {
        if foreground() != self.window { return false; }
        let Ok(Some(now)) = uia.selection(self.window) else { return false };
        now.field == self.field && now.text == self.text
            && unsafe { self.range.Compare(&now.range).is_ok_and(|b| b.as_bool()) }
            && foreground() == self.window
    }
}

pub fn classify(el: &IUIAutomationElement) -> (Focus, String) {
    unsafe {
        let ct = el.CurrentControlType().unwrap_or_default();
        let cls = el.CurrentClassName().map(|b| b.to_string()).unwrap_or_default();
        let desc = format!("{}:{cls}", ct.0);
        if el.CurrentIsPassword().map(|b| b.as_bool()).unwrap_or(false) {
            return (Focus::Password, desc);
        }
        let writable = el
            .GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId)
            .ok()
            .map(|v| !v.CurrentIsReadOnly().map(|b| b.as_bool()).unwrap_or(true));
        let has_text = el
            .GetCurrentPatternAs::<IUIAutomationTextPattern>(UIA_TextPatternId)
            .is_ok();
        let f = if writable == Some(true) {
            Focus::Editable
        } else if ct == UIA_EditControlTypeId {
            if writable == Some(false) {
                Focus::NotEditable
            } else {
                Focus::Editable
            }
        } else if ct == UIA_DocumentControlTypeId {
            // 浏览器没点进输入框时，焦点在整页上：有只读的值（网址）。Word、记事本的正文没有只读值。
            if writable == Some(false) {
                Focus::NotEditable
            } else if has_text {
                Focus::Editable
            } else {
                Focus::Unknown
            }
        } else if has_text {
            Focus::Unknown
        } else if [
            UIA_ListControlTypeId,
            UIA_ListItemControlTypeId,
            UIA_TreeControlTypeId,
            UIA_TreeItemControlTypeId,
            UIA_ButtonControlTypeId,
            UIA_MenuItemControlTypeId,
            UIA_TabItemControlTypeId,
            UIA_HyperlinkControlTypeId,
            UIA_ImageControlTypeId,
            UIA_CheckBoxControlTypeId,
            UIA_RadioButtonControlTypeId,
            UIA_DataItemControlTypeId,
            UIA_TableControlTypeId,
            UIA_HeaderItemControlTypeId,
            UIA_SliderControlTypeId,
            UIA_SplitButtonControlTypeId,
            UIA_TitleBarControlTypeId,
        ]
        .contains(&ct)
        {
            Focus::NotEditable
        } else {
            Focus::Unknown
        };
        (f, desc)
    }
}

#[windows::core::implement(IUIAutomationEventHandler)]
struct TextChanged(std::sync::mpsc::SyncSender<()>);

impl IUIAutomationEventHandler_Impl for TextChanged_Impl {
    fn HandleAutomationEvent(
        &self, _: windows_core::Ref<'_, IUIAutomationElement>, _: UIA_EVENT_ID,
    ) -> windows_core::Result<()> {
        let _ = self.0.try_send(());
        Ok(())
    }
}

pub struct TextEvents<'a> {
    uia: &'a Uia,
    element: &'a IUIAutomationElement,
    handler: IUIAutomationEventHandler,
    rx: std::sync::mpsc::Receiver<()>,
}

impl TextEvents<'_> {
    /// 等文字变化事件，最多 140 ms。返回这段时间里是否真来了事件（判断组字要用）。
    pub fn wait(&self) -> bool {
        self.rx.recv_timeout(Duration::from_millis(140)).is_ok()
    }
}

impl Drop for TextEvents<'_> {
    fn drop(&mut self) {
        unsafe {
            let _ = self.uia.0.RemoveAutomationEventHandler(UIA_Text_TextChangedEventId, self.element, &self.handler);
        }
    }
}

impl Uia {
    pub fn text_events<'a>(&'a self, el: &'a IUIAutomationElement) -> TextEvents<'a> {
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        let handler: IUIAutomationEventHandler = TextChanged(tx).into();
        unsafe {
            let _ = self.0.AddAutomationEventHandler(
                UIA_Text_TextChangedEventId, el, TreeScope_Element, None, &handler,
            );
        }
        TextEvents { uia: self, element: el, handler, rx }
    }

    pub fn field_id(&self) -> Option<Vec<i32>> {
        let el = self.focused()?;
        field_id(&el)
    }
}

pub fn field_id(el: &IUIAutomationElement) -> Option<Vec<i32>> {
    unsafe {
        if el.CurrentIsPassword().ok()?.as_bool() { return None; }
        let id = runtime_id(el.GetRuntimeId().ok()?);
        (!id.is_empty()).then_some(id)
    }
}

/// 输入法组字范围里的文字（读不到算空）。注意 Chromium / Electron（Claude、ChatGPT）上屏后不清空这个范围，
/// 会一直停在刚上屏的字上，单看它分不清是否在组字；判定见 `learn::ImeWatch`。
pub fn composition_text(el: &IUIAutomationElement) -> String {
    unsafe {
        el.GetCurrentPatternAs::<IUIAutomationTextEditPattern>(UIA_TextEditPatternId)
            .and_then(|pattern| pattern.GetActiveComposition())
            .and_then(|range| range.GetText(64))
            .map(|text| text.to_string())
            .unwrap_or_default()
    }
}

pub enum EditWindow {
    Local(IUIAutomationTextRange),
    Editor,
    Value,
}

impl EditWindow {
    /// Capture a live range around the paste. Reusing it keeps the window fixed
    /// when the user moves the caret inside the inserted text to correct a word.
    pub fn near_caret(el: &IUIAutomationElement, length: usize) -> Option<Self> {
        unsafe {
            let pattern = el.GetCurrentPatternAs::<IUIAutomationTextPattern>(UIA_TextPatternId).ok()?;
            let caret = el.GetCurrentPatternAs::<IUIAutomationTextPattern2>(UIA_TextPattern2Id)
                .ok().and_then(|p| {
                    let mut active = windows_core::BOOL::default();
                    let range = p.GetCaretRange(&mut active).ok()?;
                    active.as_bool().then_some(range)
                }).or_else(|| pattern.GetSelection().ok()?.GetElement(0).ok())?;
            caret.MoveEndpointByUnit(TextPatternRangeEndpoint_Start, TextUnit_Character, -(length as i32 + 160)).ok()?;
            caret.MoveEndpointByUnit(TextPatternRangeEndpoint_End, TextUnit_Character, 160).ok()?;
            Some(Self::Local(caret))
        }
    }

    pub fn read(&self, el: &IUIAutomationElement, limit: usize) -> Option<String> {
        unsafe {
            if el.CurrentIsPassword().ok()?.as_bool() { return None; }
            let value = match self {
                Self::Local(range) => range.GetText(limit as i32 + 1).ok()?,
                Self::Editor => {
                    if el.CurrentControlType().ok()? != UIA_EditControlTypeId { return None; }
                    el.GetCurrentPatternAs::<IUIAutomationTextPattern>(UIA_TextPatternId)
                        .ok()?.DocumentRange().ok()?.GetText(limit as i32 + 1).ok()?
                }
                Self::Value => el.GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId)
                    .ok()?.CurrentValue().ok()?,
            };
            (value.len() <= limit).then(|| value.to_string())
        }
    }
}

/// 两个元素是不是同一个控件（比运行时 ID）。
pub fn same_element(a: &IUIAutomationElement, b: &IUIAutomationElement) -> bool {
    unsafe {
        let ia = a.cast::<IUIAutomationElement>().ok();
        let ib = b.cast::<IUIAutomationElement>().ok();
        match (ia, ib) {
            (Some(x), Some(y)) => x
                .GetRuntimeId()
                .ok()
                .zip(y.GetRuntimeId().ok())
                .map(|(p, q)| runtime_id(p) == runtime_id(q))
                .unwrap_or(false),
            _ => false,
        }
    }
}

fn runtime_id(sa: *mut windows::Win32::System::Com::SAFEARRAY) -> Vec<i32> {
    unsafe {
        if sa.is_null() {
            return Vec::new();
        }
        let n = (*sa).rgsabound[0].cElements as usize;
        let data = (*sa).pvData as *const i32;
        let v = std::slice::from_raw_parts(data, n).to_vec();
        let _ = windows::Win32::System::Ole::SafeArrayDestroy(sa);
        v
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ball_center_is_stable_and_clamped_on_negative_monitors() {
        assert_eq!(midpoint(0, 3840), 1920);
        assert_eq!(midpoint(-3840, 0), -1920);
        assert_eq!(axis_position(midpoint(-3840, 0), 120, -3840, 0), -1980);
        assert_eq!(axis_position(600, 80, 0, 1920), 560);
        assert_eq!(axis_position(-600, 120, -1920, 0), -660);
        assert_eq!(axis_position(-2, 120, -1920, 0), -120);
        assert_eq!(axis_position(1, 80, 0, 1920), 0);
    }

    #[test]
    fn rewrite_requires_positive_editability_and_no_readonly_evidence() {
        assert!(can_rewrite(true, false, Some(true), None));
        assert!(can_rewrite(false, true, None, Some(true)));
        assert!(!can_rewrite(false, false, Some(true), Some(true)));
        assert!(!can_rewrite(false, true, Some(true), None));
        assert!(!can_rewrite(true, false, Some(true), Some(false)));
        assert!(!can_rewrite(true, false, Some(false), Some(true)));
        assert!(!can_rewrite(true, false, None, None));
    }

    #[test]
    fn packed_hotkey_helpers() {
        let p = pack(&[VK_LMENU_U32, b'Q' as u32]);
        assert_eq!(packed_len(p), 2);
        assert!(packed_contains(p, VK_LMENU_U32));
        assert!(packed_contains(p, b'Q' as u32));
        assert!(!packed_contains(p, VK_RMENU_U32));
        assert!(packed_has_alt(p));
        let reg = packed_to_reg_hotkey(p);
        assert_eq!(reg, Some((MOD_ALT | MOD_NOREPEAT, b'Q' as u32)));

        // 纯修饰键组合不注册 RegisterHotKey（由 WH_KEYBOARD_LL + Raw Input 处理）
        let mod_only = pack(&[VK_LCONTROL_U32, VK_LMENU_U32]);
        assert_eq!(packed_to_reg_hotkey(mod_only), None);
        assert!(packed_has_alt(mod_only));
    }
}
