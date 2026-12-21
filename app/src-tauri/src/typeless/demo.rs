//! 双窗演示。焦点一直留给右边的 Typeless，山谷只往指定的空白记事本插字。
//! 不共享剪贴板、不模拟切窗，也不根据哪一边先出结果来分流。
use crate::win;
use windows::core::BOOL;
use windows::Win32::Foundation::{HWND, LPARAM, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{MonitorFromWindow, MONITOR_DEFAULTTONEAREST};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumChildWindows, EnumWindows, GetGUIThreadInfo, GetWindowRect, GetWindowTextW,
    GetWindowThreadProcessId, IsIconic, IsWindowVisible, SendMessageTimeoutW, GUITHREADINFO,
    SMTO_ABORTIFHUNG, SMTO_ERRORONEXIT, WM_GETTEXTLENGTH,
};

const LEFT: &str = "山谷 Valley";
const RIGHT: &str = "Typeless";
const EM_REPLACESEL: u32 = 0x00c2;

#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) struct Pair {
    left: isize,
    edit: isize,
    right: isize,
    focused: isize,
    pub left_x: i32,
    pub right_x: i32,
}

fn matches_title(title: &str, name: &str) -> bool {
    let file = title.trim_start_matches(['*', '●', ' ']).split(" - ").next().unwrap_or("");
    file.eq_ignore_ascii_case(name) || file.eq_ignore_ascii_case(&format!("{name}.txt"))
}

fn notepad(h: HWND, name: &str) -> Option<RECT> {
    unsafe {
        let mut title = [0u16; 256];
        let mut rect = RECT::default();
        if !IsWindowVisible(h).as_bool() || IsIconic(h).as_bool()
            || win::class_name(h.0 as _) != "Notepad" { return None; }
        let n = GetWindowTextW(h, &mut title);
        if n <= 0 || !matches_title(&String::from_utf16_lossy(&title[..n as usize]), name)
            || !win::exe_name(h.0 as _).eq_ignore_ascii_case("notepad.exe") { return None; }
        GetWindowRect(h, &mut rect).ok()?;
        Some(rect)
    }
}

fn editor(h: HWND) -> bool {
    (unsafe { IsWindowVisible(h).as_bool() })
        && matches!(win::class_name(h.0 as _).to_ascii_lowercase().as_str(), "edit" | "richeditd2dpt" | "richedit50w")
}

unsafe extern "system" fn collect_windows(h: HWND, p: LPARAM) -> BOOL {
    if notepad(h, LEFT).is_some() {
        (*(p.0 as *mut Vec<HWND>)).push(h);
    }
    BOOL(1)
}

unsafe extern "system" fn collect_editors(h: HWND, p: LPARAM) -> BOOL {
    if editor(h) { (*(p.0 as *mut Vec<HWND>)).push(h); }
    BOOL(1)
}

fn message(h: HWND, msg: u32, wp: usize, lp: isize) -> Option<usize> {
    let mut result = 0;
    let ok = unsafe {
        SendMessageTimeoutW(h, msg, WPARAM(wp), LPARAM(lp), SMTO_ABORTIFHUNG | SMTO_ERRORONEXIT,
            200, Some(&mut result))
    };
    (ok.0 != 0).then_some(result)
}

fn centers(l: RECT, r: RECT) -> Option<(i32, i32)> {
    // 允许贴靠时窗口阴影略有重叠。
    if l.right > r.left + 32 || l.top.max(r.top) >= l.bottom.min(r.bottom) { return None; }
    Some((l.left + (l.right - l.left) / 2, r.left + (r.right - r.left) / 2))
}

impl Pair {
    pub(crate) fn detect(right: isize) -> Option<Self> {
        let r = HWND(right as _);
        let rr = notepad(r, RIGHT)?;
        unsafe {
            let mut gui = GUITHREADINFO { cbSize: std::mem::size_of::<GUITHREADINFO>() as _, ..Default::default() };
            GetGUIThreadInfo(GetWindowThreadProcessId(r, None), &mut gui).ok()?;
            if gui.hwndActive != r || !editor(gui.hwndFocus) { return None; }
            let mut windows: Vec<HWND> = vec![];
            EnumWindows(Some(collect_windows), LPARAM(&mut windows as *mut _ as _)).ok()?;
            let &[left] = windows.as_slice() else { return None };
            if MonitorFromWindow(left, MONITOR_DEFAULTTONEAREST) != MonitorFromWindow(r, MONITOR_DEFAULTTONEAREST) {
                return None;
            }
            let (left_x, right_x) = centers(notepad(left, LEFT)?, rr)?;
            let mut edits: Vec<HWND> = vec![];
            let _ = EnumChildWindows(Some(left), Some(collect_editors), LPARAM(&mut edits as *mut _ as _));
            let &[edit] = edits.as_slice() else { return None };
            if message(edit, WM_GETTEXTLENGTH, 0, 0)? != 0 { return None; }
            Some(Self { left: left.0 as _, edit: edit.0 as _, right, focused: gui.hwndFocus.0 as _, left_x, right_x })
        }
    }

    pub(crate) fn insert(self, text: &str) -> bool {
        if text.is_empty() || text.contains('\0') || win::foreground() != self.right
            || Self::detect(self.right) != Some(self) { return false; }
        let edit = HWND(self.edit as _);
        let wide: Vec<u16> = text.encode_utf16().chain([0]).collect();
        message(edit, EM_REPLACESEL, 1, wide.as_ptr() as isize).is_some()
            && message(edit, WM_GETTEXTLENGTH, 0, 0).is_some_and(|n| n > 0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_demo_names_in_notepad() {
        assert!(matches_title("*Typeless.txt - 记事本", RIGHT));
        assert!(matches_title("山谷 Valley - Notepad", LEFT));
        for title in ["Typeless.txt.bak - 记事本", "My Typeless", "Typeless 2.txt", "Typeless.md"] {
            assert!(!matches_title(title, RIGHT));
        }
    }
    #[test]
    fn split_windows_on_negative_coordinates() {
        let l = RECT { left: -1920, right: -952, top: 0, bottom: 900 };
        let r = RECT { left: -968, right: 0, top: 0, bottom: 900 };
        assert_eq!(centers(l, r), Some((-1436, -484)));
        assert_eq!(centers(r, l), None);
        assert_eq!(centers(l, l), None);
    }
}
