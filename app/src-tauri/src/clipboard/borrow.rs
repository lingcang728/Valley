//! 听写粘贴时临时借用系统剪贴板：
//! - `restore = true` 时按白名单完整备份原有格式，写入听写文字时带 Windows 隐私/免历史标记；
//! - 粘贴后仅在剪贴板序号与文字均未变化时，在单次 `OpenClipboard` 内写回原格式并带三项免历史标记；
//! - `restore = false` 与普通复制不带免历史标记。
use std::time::{Duration, Instant};

use arboard::SetExtWindows;
use windows::core::w;
use windows::Win32::Foundation::{GlobalFree, HANDLE, HGLOBAL};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, EnumClipboardFormats, GetClipboardData, OpenClipboard,
    RegisterClipboardFormatW, SetClipboardData,
};
#[cfg(test)]
use windows::Win32::System::DataExchange::IsClipboardFormatAvailable;
use windows::Win32::System::Memory::{
    GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock, GMEM_MOVEABLE,
};
use windows::Win32::System::Ole::{
    CF_BITMAP, CF_DIB, CF_DIBV5, CF_HDROP, CF_TEXT, CF_UNICODETEXT,
};

use crate::win;

/// 剪贴板快照允许保存的最大总字节数（沿用原有 32 MiB 上限）。
pub(crate) const MAX_SNAPSHOT_BYTES: usize = 32 * 1024 * 1024;
/// 可选富文本格式（HTML、RTF）的总读取时间预算。
const RICH_FORMAT_BUDGET: Duration = Duration::from_millis(80);
const EXCLUDE_ZERO: [u8; 4] = 0u32.to_ne_bytes();

/// 一次 `OpenClipboard` 会话的 RAII 锁。
struct ClipboardLock;

impl ClipboardLock {
    fn open_retry() -> Result<Self, &'static str> {
        for attempt in 0..5 {
            if unsafe { OpenClipboard(None) }.is_ok() {
                return Ok(Self);
            }
            if attempt < 4 {
                std::thread::sleep(Duration::from_millis(10));
            }
        }
        Err("剪贴板打不开")
    }
}

impl Drop for ClipboardLock {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseClipboard();
        }
    }
}

#[derive(Clone, Copy)]
struct KnownFormats {
    html: u32,
    rtf: u32,
    drop_effect: u32,
    png: u32,
    viewer_ignore: u32,
    exclude_monitor: u32,
    allow_history: u32,
    allow_cloud: u32,
}

impl KnownFormats {
    fn get() -> Self {
        unsafe {
            Self {
                html: RegisterClipboardFormatW(w!("HTML Format")),
                rtf: RegisterClipboardFormatW(w!("Rich Text Format")),
                drop_effect: RegisterClipboardFormatW(w!("Preferred DropEffect")),
                png: RegisterClipboardFormatW(w!("PNG")),
                viewer_ignore: RegisterClipboardFormatW(w!("Clipboard Viewer Ignore")),
                exclude_monitor: RegisterClipboardFormatW(w!(
                    "ExcludeClipboardContentFromMonitorProcessing"
                )),
                allow_history: RegisterClipboardFormatW(w!("CanIncludeInClipboardHistory")),
                allow_cloud: RegisterClipboardFormatW(w!("CanUploadToCloudClipboard")),
            }
        }
    }
}

/// 备份下来的剪贴板白名单格式快照。
pub(crate) struct Snapshot {
    entries: Vec<(u32, Vec<u8>)>,
    plain_text: Option<String>,
}

impl Snapshot {
    pub(crate) fn plain_text(&self) -> Option<&str> {
        self.plain_text.as_deref()
    }
}

pub fn open_clipboard_retry() -> Result<arboard::Clipboard, &'static str> {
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

pub fn set_clipboard_retry(cb: &mut arboard::Clipboard, text: &str) -> Result<(), &'static str> {
    set_clipboard_text_retry(cb, text, false)
}

fn set_clipboard_text_retry(
    cb: &mut arboard::Clipboard,
    text: &str,
    private: bool,
) -> Result<(), &'static str> {
    for attempt in 0..3 {
        let res = if private {
            cb.set()
                .exclude_from_monitoring()
                .exclude_from_cloud()
                .exclude_from_history()
                .text(text.to_string())
        } else {
            cb.set_text(text.to_string())
        };
        if res.is_ok() {
            return Ok(());
        }
        if attempt < 2 {
            std::thread::sleep(Duration::from_millis(25));
        }
    }
    Err("剪贴板写不进去")
}

pub fn copy_to_clipboard(text: &str) -> bool {
    open_clipboard_retry()
        .and_then(|mut cb| set_clipboard_retry(&mut cb, text))
        .is_ok()
}

/// 按白名单读取一个 HGLOBAL 格式的原始字节。遇到超限、空句柄或读取失败时返回 None，绝不 panic。
unsafe fn read_hglobal_bounded(fmt: u32, remaining: usize) -> Option<Vec<u8>> {
    if fmt == 0 {
        return None;
    }
    let handle = GetClipboardData(fmt).ok()?;
    if handle.0.is_null() {
        return None;
    }
    let mem = HGLOBAL(handle.0);
    let size = GlobalSize(mem);
    if size == 0 || size > remaining {
        return None;
    }
    let ptr = GlobalLock(mem) as *const u8;
    if ptr.is_null() {
        return None;
    }
    let bytes = std::slice::from_raw_parts(ptr, size).to_vec();
    let _ = GlobalUnlock(mem);
    Some(bytes)
}

fn decode_utf16_clipboard(bytes: &[u8]) -> Option<String> {
    if bytes.len() < 2 {
        return None;
    }
    let mut units = Vec::with_capacity(bytes.len() / 2);
    for chunk in bytes.chunks_exact(2) {
        let unit = u16::from_ne_bytes([chunk[0], chunk[1]]);
        if unit == 0 {
            break;
        }
        units.push(unit);
    }
    Some(String::from_utf16_lossy(&units))
}

unsafe fn set_hglobal_format(fmt: u32, data: &[u8]) -> bool {
    if fmt == 0 {
        return false;
    }
    // GlobalAlloc(GMEM_MOVEABLE, 0) 会返回不可 Lock 的空块；空标记统一写 4 字节 0。
    let payload = if data.is_empty() { &EXCLUDE_ZERO[..] } else { data };
    let Ok(mem) = GlobalAlloc(GMEM_MOVEABLE, payload.len()) else {
        return false;
    };
    let ptr = GlobalLock(mem) as *mut u8;
    if ptr.is_null() {
        let _ = GlobalFree(Some(mem));
        return false;
    }
    std::ptr::copy_nonoverlapping(payload.as_ptr(), ptr, payload.len());
    let _ = GlobalUnlock(mem);
    if SetClipboardData(fmt, Some(HANDLE(mem.0))).is_err() {
        let _ = GlobalFree(Some(mem));
        return false;
    }
    true
}

/// 判断可选富文本格式（HTML、RTF）已耗时间是否仍在总预算内。
#[inline]
fn within_rich_budget(elapsed: Duration, budget: Duration) -> bool {
    elapsed < budget
}

/// 按顺序读取可选富文本格式（HTML、RTF），每次读取前检查是否仍在 `budget` 内；超时即跳过剩余项。
/// 单次 `GetClipboardData` 无法中途打断，不为此另开线程。
fn read_within_budget(
    formats: &[u32],
    budget: Duration,
    mut elapsed: impl FnMut() -> Duration,
    mut read_one: impl FnMut(u32),
) {
    for &fmt in formats {
        if fmt == 0 {
            continue;
        }
        if !within_rich_budget(elapsed(), budget) {
            break;
        }
        read_one(fmt);
    }
}

/// 按白名单捕获剪贴板快照：
/// `EnumClipboardFormats` 只枚举现有格式 ID，不触发延迟渲染；但读取具体格式调用 `GetClipboardData`
/// 仍会触发来源程序（如 Word / Excel）当场生成数据。因此有文字或文件清单时不再读图片，
/// 且可选的 HTML、RTF 共享 80 ms 读取预算（单次 `GetClipboardData` 无法中途打断，不为此另开线程）。
pub(crate) fn capture_snapshot() -> Option<Snapshot> {
    capture_snapshot_bounded(MAX_SNAPSHOT_BYTES)
}

fn capture_snapshot_bounded(max_bytes: usize) -> Option<Snapshot> {
    let mut rich_started: Option<Instant> = None;
    capture_snapshot_with(max_bytes, RICH_FORMAT_BUDGET, || {
        rich_started.get_or_insert_with(Instant::now).elapsed()
    })
}

fn capture_snapshot_with(
    max_bytes: usize,
    rich_budget: Duration,
    elapsed_rich: impl FnMut() -> Duration,
) -> Option<Snapshot> {
    let _lock = ClipboardLock::open_retry().ok()?;
    let known = KnownFormats::get();

    // EnumClipboardFormats 仅枚举格式 ID，不触发延迟渲染；真正触发延迟渲染的是下面的 GetClipboardData。
    let mut present = Vec::new();
    let mut cur = 0u32;
    loop {
        cur = unsafe { EnumClipboardFormats(cur) };
        if cur == 0 {
            break;
        }
        present.push(cur);
    }
    if present.is_empty() {
        return None;
    }
    let has = |fmt: u32| fmt != 0 && present.contains(&fmt);

    let mut entries: Vec<(u32, Vec<u8>)> = Vec::new();
    let mut total = 0usize;
    let mut plain_text = None;

    let take = |fmt: u32, out: &mut Vec<(u32, Vec<u8>)>, total: &mut usize| -> bool {
        let remaining = max_bytes.saturating_sub(*total);
        let Some(bytes) = (unsafe { read_hglobal_bounded(fmt, remaining) }) else {
            return false;
        };
        *total += bytes.len();
        out.push((fmt, bytes));
        true
    };

    // 1. 主内容（不受 80 ms 预算限制）：先 Unicode 文字或文件清单（含 Preferred DropEffect）。
    let cf_unicode = CF_UNICODETEXT.0 as u32;
    let cf_text = CF_TEXT.0 as u32;
    let cf_hdrop = CF_HDROP.0 as u32;
    let has_text = has(cf_unicode) || has(cf_text);
    let has_files = has(cf_hdrop);

    if has_text && take(cf_unicode, &mut entries, &mut total) {
        if let Some((_, bytes)) = entries.last() {
            plain_text = decode_utf16_clipboard(bytes);
        }
    }
    if has_files && take(cf_hdrop, &mut entries, &mut total) && has(known.drop_effect) {
        take(known.drop_effect, &mut entries, &mut total);
    }

    // 2. 可选富文本：先 HTML、最后 RTF，共享 80 ms 总预算；超时后跳过剩余项。
    // 单次 GetClipboardData 无法中途打断，不为此另开线程。
    let optional_rich = [
        if has(known.html) { known.html } else { 0 },
        if has(known.rtf) { known.rtf } else { 0 },
    ];
    read_within_budget(&optional_rich, rich_budget, elapsed_rich, |fmt| {
        take(fmt, &mut entries, &mut total);
    });

    // 3. 图片：仅在没有 Unicode 文字且没有文件清单时才读取 PNG / DIB / BITMAP。
    if !has_text && !has_files {
        if has(known.png) {
            take(known.png, &mut entries, &mut total);
        }
        let cf_dibv5 = CF_DIBV5.0 as u32;
        let cf_dib = CF_DIB.0 as u32;
        let cf_bitmap = CF_BITMAP.0 as u32;
        if has(cf_dibv5) {
            take(cf_dibv5, &mut entries, &mut total);
        } else if has(cf_dib) {
            take(cf_dib, &mut entries, &mut total);
        } else if has(cf_bitmap) {
            if !take(cf_dibv5, &mut entries, &mut total) {
                take(cf_dib, &mut entries, &mut total);
            }
        }
    }

    if entries.is_empty() {
        return None;
    }

    // 若原内容带旧版 Clipboard Viewer Ignore 标记，也顺带留着（三项标准免历史标记在写回时固定附加）。
    if has(known.viewer_ignore) {
        let bytes = unsafe { read_hglobal_bounded(known.viewer_ignore, 64) }.unwrap_or_default();
        entries.push((known.viewer_ignore, bytes));
    }

    Some(Snapshot { entries, plain_text })
}

/// 仅在剪贴板序号未变且文本仍是刚才写入的听写内容时，单次打开剪贴板写回原格式并附三项免历史标记。
pub(crate) fn restore_if_unchanged(
    snapshot: &Snapshot,
    seq_after: u32,
    expected_text: &str,
) -> bool {
    if win::clipboard_seq() != seq_after {
        return false;
    }
    let Ok(_lock) = ClipboardLock::open_retry() else {
        return false;
    };
    if win::clipboard_seq() != seq_after {
        return false;
    }
    let current = unsafe { read_hglobal_bounded(CF_UNICODETEXT.0 as u32, MAX_SNAPSHOT_BYTES) }
        .and_then(|b| decode_utf16_clipboard(&b));
    if current.as_deref() != Some(expected_text) {
        return false;
    }
    if unsafe { EmptyClipboard() }.is_err() {
        return false;
    }
    let mut wrote_any = false;
    for (fmt, data) in &snapshot.entries {
        if unsafe { set_hglobal_format(*fmt, data) } {
            wrote_any = true;
        }
    }
    if wrote_any {
        let known = KnownFormats::get();
        unsafe {
            set_hglobal_format(known.exclude_monitor, &EXCLUDE_ZERO);
            set_hglobal_format(known.allow_history, &EXCLUDE_ZERO);
            set_hglobal_format(known.allow_cloud, &EXCLUDE_ZERO);
        }
    }
    drop(_lock);
    if wrote_any {
        super::mark_own();
    }
    wrote_any
}

/// 检查当前剪贴板是否同时带有三项 Windows 免监控/免历史/免云端标记（测试与诊断用）。
#[cfg(test)]
pub(crate) fn has_all_exclusion_flags() -> bool {
    let known = KnownFormats::get();
    unsafe {
        if IsClipboardFormatAvailable(known.exclude_monitor).is_err()
            || IsClipboardFormatAvailable(known.allow_history).is_err()
            || IsClipboardFormatAvailable(known.allow_cloud).is_err()
        {
            return false;
        }
        let Ok(_lock) = ClipboardLock::open_retry() else {
            return false;
        };
        let is_zero = |fmt: u32| -> bool {
            read_hglobal_bounded(fmt, 64)
                .is_some_and(|b| b.len() >= 4 && u32::from_ne_bytes([b[0], b[1], b[2], b[3]]) == 0)
        };
        is_zero(known.allow_history) && is_zero(known.allow_cloud)
    }
}

/// 极速无阻塞粘贴：写入剪贴板（3×25ms 退避重试防瞬时锁占用）→ 12ms 后发 Ctrl+V → 立刻返回让胶囊秒隐；
/// 若 `restore` 为 true，写入时带免历史标记，后台线程 260ms 后按剪贴板序号与内容校验无新复制再还原原剪贴板全部白名单格式。
pub fn paste_text_fast(
    text: &str,
    restore: bool,
    valid: impl FnOnce() -> bool,
) -> Result<(), &'static str> {
    let prev = if restore { capture_snapshot() } else { None };
    let mut cb = open_clipboard_retry()?;
    super::passing(text, true);
    if let Some(t) = prev.as_ref().and_then(Snapshot::plain_text) {
        super::passing(t, false);
    }
    set_clipboard_text_retry(&mut cb, text, restore)?;
    let seq_after = win::clipboard_seq();
    super::mark_own();
    drop(cb);
    std::thread::sleep(Duration::from_millis(12));
    let sent = valid() && win::clipboard_seq() == seq_after && win::send_paste();
    if let Some(snapshot) = prev.filter(|_| sent) {
        let expected = text.to_string();
        std::thread::Builder::new()
            .name("cb-restore".into())
            .spawn(move || {
                std::thread::sleep(Duration::from_millis(260));
                restore_if_unchanged(&snapshot, seq_after, &expected);
            })
            .ok();
    }
    if sent {
        Ok(())
    } else {
        Err("目标已变化或粘贴失败")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::c_void;
    use std::os::windows::ffi::OsStrExt;
    use std::path::PathBuf;
    use windows::Win32::UI::Shell::DROPFILES;

    const ISOLATED_ENV: &str = "VALLEY_CLIPBOARD_ISOLATED";

    #[link(name = "user32")]
    extern "system" {
        fn CreateWindowStationW(
            lpwinsta: *const u16,
            dwflags: u32,
            dwdesiredaccess: u32,
            lpsa: *const c_void,
        ) -> *mut c_void;
        fn SetProcessWindowStation(hwinsta: *mut c_void) -> i32;
        fn CloseWindowStation(hwinsta: *mut c_void) -> i32;
    }

    /// 在独立子进程里切换到私有 Window Station 后再执行测试，绝不碰用户正在用的系统剪贴板。
    fn run_in_private_winsta(test_full_name: &str, body: impl FnOnce()) {
        if std::env::var_os(ISOLATED_ENV).is_some() {
            const WINSTA_ALL_ACCESS: u32 = 0x000F_037F;
            let winsta = unsafe {
                CreateWindowStationW(std::ptr::null(), 0, WINSTA_ALL_ACCESS, std::ptr::null())
            };
            assert!(!winsta.is_null(), "CreateWindowStationW failed");
            let ok = unsafe { SetProcessWindowStation(winsta) };
            assert!(ok != 0, "SetProcessWindowStation failed");
            body();
            unsafe {
                let _ = CloseWindowStation(winsta);
            }
            return;
        }
        let seq_before = win::clipboard_seq();
        let exe = std::env::current_exe().expect("current_exe");
        let output = std::process::Command::new(exe)
            .args(["--exact", test_full_name, "--nocapture"])
            .env(ISOLATED_ENV, "1")
            .output()
            .expect("spawn isolated clipboard test");
        let seq_after = win::clipboard_seq();
        assert_eq!(
            seq_before, seq_after,
            "isolated clipboard test must not alter the host clipboard"
        );
        assert!(
            output.status.success(),
            "isolated test {test_full_name} failed:\nstdout:\n{}\nstderr:\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }

    fn set_raw_formats(items: &[(u32, &[u8])]) {
        let _lock = ClipboardLock::open_retry().expect("open clipboard");
        unsafe {
            EmptyClipboard().expect("empty clipboard");
            for (fmt, data) in items {
                assert!(set_hglobal_format(*fmt, data), "set format {fmt} failed");
            }
        }
    }

    fn read_raw_format(fmt: u32) -> Option<Vec<u8>> {
        let _lock = ClipboardLock::open_retry().ok()?;
        unsafe { read_hglobal_bounded(fmt, MAX_SNAPSHOT_BYTES) }
    }

    fn build_hdrop_bytes(paths: &[&str]) -> Vec<u8> {
        let head = std::mem::size_of::<DROPFILES>();
        let mut wide: Vec<u16> = paths
            .iter()
            .flat_map(|p| std::ffi::OsStr::new(p).encode_wide().chain([0]))
            .collect();
        wide.push(0);
        let mut buf = vec![0u8; head + wide.len() * 2];
        unsafe {
            (buf.as_mut_ptr() as *mut DROPFILES).write_unaligned(DROPFILES {
                pFiles: head as u32,
                fWide: true.into(),
                ..Default::default()
            });
            std::ptr::copy_nonoverlapping(
                wide.as_ptr() as *const u8,
                buf.as_mut_ptr().add(head),
                wide.len() * 2,
            );
        }
        buf
    }

    fn utf16_nul_bytes(s: &str) -> Vec<u8> {
        s.encode_utf16()
            .chain([0])
            .flat_map(u16::to_ne_bytes)
            .collect()
    }

    fn borrow_cycle(temp_text: &str, restore: bool, mutate_between: impl FnOnce()) -> bool {
        let prev = if restore { capture_snapshot() } else { None };
        let mut cb = open_clipboard_retry().expect("open cb");
        set_clipboard_text_retry(&mut cb, temp_text, restore).expect("write temp");
        let seq_after = win::clipboard_seq();
        drop(cb);
        mutate_between();
        if let Some(snap) = prev {
            restore_if_unchanged(&snap, seq_after, temp_text)
        } else {
            false
        }
    }

    #[test]
    fn borrow_plain_text_sets_exclusion_flags_and_restores() {
        run_in_private_winsta(
            "clipboard::borrow::tests::borrow_plain_text_sets_exclusion_flags_and_restores",
            || {
                assert!(copy_to_clipboard("原有纯文字"));
                assert!(
                    !has_all_exclusion_flags(),
                    "normal copy must not add exclusion flags"
                );

                let restored = borrow_cycle("听写临时文字", true, || {
                    assert!(
                        has_all_exclusion_flags(),
                        "temporary borrow write must set all three exclusion flags"
                    );
                    let mut cb = open_clipboard_retry().unwrap();
                    assert_eq!(cb.get_text().unwrap(), "听写临时文字");
                });
                assert!(restored);
                assert!(
                    has_all_exclusion_flags(),
                    "restored clipboard must carry all three exclusion flags"
                );
                let mut cb = open_clipboard_retry().unwrap();
                assert_eq!(cb.get_text().unwrap(), "原有纯文字");

                // restore=false 为正常复制，不加免历史标记。
                assert!(!borrow_cycle("不还原的听写", false, || {}));
                assert!(
                    !has_all_exclusion_flags(),
                    "restore=false must not add exclusion flags"
                );
                assert_eq!(cb.get_text().unwrap(), "不还原的听写");
            },
        );
    }

    #[test]
    fn borrow_preserves_html_rtf_and_unicode_together() {
        run_in_private_winsta(
            "clipboard::borrow::tests::borrow_preserves_html_rtf_and_unicode_together",
            || {
                let known = KnownFormats::get();
                let text_bytes = utf16_nul_bytes("带格式文字");
                let html_bytes = b"Version:0.9\r\n<b>hello</b>\0".to_vec();
                let rtf_bytes = br"{\rtf1\ansi {\b hello}}\0".to_vec();
                set_raw_formats(&[
                    (CF_UNICODETEXT.0 as u32, &text_bytes),
                    (known.html, &html_bytes),
                    (known.rtf, &rtf_bytes),
                ]);

                let restored = borrow_cycle("语音插入内容", true, || {
                    assert!(has_all_exclusion_flags());
                });
                assert!(restored);
                assert!(has_all_exclusion_flags());
                assert_eq!(
                    read_raw_format(CF_UNICODETEXT.0 as u32).as_deref(),
                    Some(text_bytes.as_slice())
                );
                assert_eq!(
                    read_raw_format(known.html).as_deref(),
                    Some(html_bytes.as_slice())
                );
                assert_eq!(
                    read_raw_format(known.rtf).as_deref(),
                    Some(rtf_bytes.as_slice())
                );
            },
        );
    }

    #[test]
    fn borrow_preserves_file_list_and_cut_drop_effect() {
        run_in_private_winsta(
            "clipboard::borrow::tests::borrow_preserves_file_list_and_cut_drop_effect",
            || {
                let known = KnownFormats::get();
                let hdrop = build_hdrop_bytes(&[r"C:\Temp\alpha.txt", r"C:\Temp\中文文件.png"]);
                const DROPEFFECT_MOVE: [u8; 4] = 2u32.to_ne_bytes();
                set_raw_formats(&[
                    (CF_HDROP.0 as u32, &hdrop),
                    (known.drop_effect, &DROPEFFECT_MOVE),
                ]);

                let restored = borrow_cycle("语音插入", true, || {
                    assert!(has_all_exclusion_flags());
                });
                assert!(restored);
                assert!(has_all_exclusion_flags());

                let mut cb = open_clipboard_retry().unwrap();
                let files = cb.get().file_list().expect("file_list restored");
                assert_eq!(
                    files,
                    vec![
                        PathBuf::from(r"C:\Temp\alpha.txt"),
                        PathBuf::from(r"C:\Temp\中文文件.png")
                    ]
                );
                assert_eq!(
                    read_raw_format(known.drop_effect).as_deref(),
                    Some(&DROPEFFECT_MOVE[..])
                );
            },
        );
    }

    #[test]
    fn borrow_preserves_image_and_password_markers() {
        run_in_private_winsta(
            "clipboard::borrow::tests::borrow_preserves_image_and_password_markers",
            || {
                let known = KnownFormats::get();
                // 1) 图片（arboard 写入 CF_DIBV5）
                let pixels: Vec<u8> = (0..4 * 3)
                    .flat_map(|i| [(i * 17) as u8, 120, 210, 255])
                    .collect();
                let mut cb = open_clipboard_retry().unwrap();
                cb.set_image(arboard::ImageData {
                    width: 4,
                    height: 3,
                    bytes: pixels.clone().into(),
                })
                .unwrap();
                drop(cb);

                let restored = borrow_cycle("语音插入", true, || {
                    assert!(has_all_exclusion_flags());
                });
                assert!(restored);
                assert!(has_all_exclusion_flags());

                let mut cb = open_clipboard_retry().unwrap();
                let img = cb.get_image().expect("image restored");
                assert_eq!((img.width, img.height), (4, 3));
                assert_eq!(img.bytes.as_ref(), pixels.as_slice());

                // 2) 密码管理器样式（带免历史标记和 Clipboard Viewer Ignore）
                let secret = utf16_nul_bytes("S3cr3t-Pass!");
                set_raw_formats(&[
                    (CF_UNICODETEXT.0 as u32, &secret),
                    (known.exclude_monitor, &EXCLUDE_ZERO),
                    (known.allow_history, &EXCLUDE_ZERO),
                    (known.allow_cloud, &EXCLUDE_ZERO),
                    (known.viewer_ignore, &EXCLUDE_ZERO),
                ]);
                let restored = borrow_cycle("听写文字", true, || {});
                assert!(restored);
                assert!(has_all_exclusion_flags());
                assert!(unsafe { IsClipboardFormatAvailable(known.viewer_ignore) }.is_ok());
                assert_eq!(cb.get_text().unwrap(), "S3cr3t-Pass!");
            },
        );
    }

    #[test]
    fn borrow_skips_restore_when_user_copies_during_paste() {
        run_in_private_winsta(
            "clipboard::borrow::tests::borrow_skips_restore_when_user_copies_during_paste",
            || {
                assert!(copy_to_clipboard("更早的旧内容"));
                let restored = borrow_cycle("听写临时文字", true, || {
                    assert!(copy_to_clipboard("用户刚新复制的内容"));
                });
                assert!(!restored, "must not overwrite user's newer clipboard copy");
                let mut cb = open_clipboard_retry().unwrap();
                assert_eq!(cb.get_text().unwrap(), "用户刚新复制的内容");
                assert!(!has_all_exclusion_flags());
            },
        );
    }

    #[test]
    fn borrow_skips_unknown_or_oversized_formats_without_failing() {
        run_in_private_winsta(
            "clipboard::borrow::tests::borrow_skips_unknown_or_oversized_formats_without_failing",
            || {
                let unknown_fmt = unsafe { RegisterClipboardFormatW(w!("ValleyTestUnknownFormat")) };
                set_raw_formats(&[(unknown_fmt, b"opaque-office-payload")]);
                assert!(
                    capture_snapshot().is_none(),
                    "unknown formats must not be read or snapshotted"
                );
                // 即使原剪贴板只有不支持的格式，借用写入也应成功并带免历史标记。
                assert!(!borrow_cycle("听写照常粘贴", true, || {
                    assert!(has_all_exclusion_flags());
                }));

                // 超过总字节上限的格式会被跳过，不会崩溃也不会阻断粘贴。
                let big = utf16_nul_bytes(&"a".repeat(200));
                set_raw_formats(&[(CF_UNICODETEXT.0 as u32, &big)]);
                assert!(capture_snapshot_bounded(64).is_none());
                assert!(capture_snapshot_bounded(MAX_SNAPSHOT_BYTES).is_some());
            },
        );
    }

    #[test]
    fn borrow_skips_images_when_text_or_files_are_present() {
        run_in_private_winsta(
            "clipboard::borrow::tests::borrow_skips_images_when_text_or_files_are_present",
            || {
                let known = KnownFormats::get();
                let text_bytes = utf16_nul_bytes("Excel 表格单元格");
                let html_bytes = b"Version:0.9\r\n<table><tr><td>1</td></tr></table>\0".to_vec();
                let fake_png = b"\x89PNG\r\n\x1a\nfake-png-bytes".to_vec();
                let fake_dib = vec![40u8; 64];

                // 1) 同时有 Unicode 文字、HTML 与图片：快照只保留文字类格式，不读 PNG / DIB。
                set_raw_formats(&[
                    (CF_UNICODETEXT.0 as u32, &text_bytes),
                    (known.html, &html_bytes),
                    (known.png, &fake_png),
                    (CF_DIBV5.0 as u32, &fake_dib),
                ]);
                let snap = capture_snapshot().expect("snapshot with text");
                let fmts: Vec<u32> = snap.entries.iter().map(|(f, _)| *f).collect();
                assert_eq!(fmts, vec![CF_UNICODETEXT.0 as u32, known.html]);

                // 2) 同时有文件清单与图片：快照只保留文件清单及 DropEffect，不读 PNG / DIB。
                let hdrop = build_hdrop_bytes(&[r"C:\Temp\photo.png"]);
                const DROPEFFECT_COPY: [u8; 4] = 1u32.to_ne_bytes();
                set_raw_formats(&[
                    (CF_HDROP.0 as u32, &hdrop),
                    (known.drop_effect, &DROPEFFECT_COPY),
                    (known.png, &fake_png),
                    (CF_DIBV5.0 as u32, &fake_dib),
                ]);
                let snap = capture_snapshot().expect("snapshot with files");
                let fmts: Vec<u32> = snap.entries.iter().map(|(f, _)| *f).collect();
                assert_eq!(fmts, vec![CF_HDROP.0 as u32, known.drop_effect]);

                // 3) 同时有文字、文件清单、HTML、RTF 时读取顺序严格为：文字 -> 文件清单(含 DropEffect) -> HTML -> RTF。
                let rtf_bytes = br"{\rtf1\ansi ok}\0".to_vec();
                set_raw_formats(&[
                    (known.rtf, &rtf_bytes),
                    (known.html, &html_bytes),
                    (CF_HDROP.0 as u32, &hdrop),
                    (known.drop_effect, &DROPEFFECT_COPY),
                    (CF_UNICODETEXT.0 as u32, &text_bytes),
                    (known.png, &fake_png),
                ]);
                let snap = capture_snapshot().expect("snapshot ordered");
                let fmts: Vec<u32> = snap.entries.iter().map(|(f, _)| *f).collect();
                assert_eq!(
                    fmts,
                    vec![
                        CF_UNICODETEXT.0 as u32,
                        CF_HDROP.0 as u32,
                        known.drop_effect,
                        known.html,
                        known.rtf,
                    ]
                );
            },
        );
    }

    #[test]
    fn rich_format_budget_pure_logic_and_snapshot_fallback() {
        // 1) 纯时间预算逻辑（无需 sleep）：
        assert!(within_rich_budget(Duration::from_millis(0), RICH_FORMAT_BUDGET));
        assert!(within_rich_budget(Duration::from_millis(79), RICH_FORMAT_BUDGET));
        assert!(!within_rich_budget(Duration::from_millis(80), RICH_FORMAT_BUDGET));

        // HTML 与 RTF 都在 80 ms 内 -> 依次都读。
        let mut times = [Duration::from_millis(0), Duration::from_millis(35)].into_iter();
        let mut read = Vec::new();
        read_within_budget(&[101, 102], RICH_FORMAT_BUDGET, || times.next().unwrap(), |f| read.push(f));
        assert_eq!(read, vec![101, 102]);

        // HTML 读完已满 80 ms -> 跳过 RTF。
        let mut times = [Duration::from_millis(0), Duration::from_millis(80)].into_iter();
        let mut read = Vec::new();
        read_within_budget(&[101, 102], RICH_FORMAT_BUDGET, || times.next().unwrap(), |f| read.push(f));
        assert_eq!(read, vec![101]);

        // 一开始就超预算 -> 两者全跳过。
        let mut read = Vec::new();
        read_within_budget(&[101, 102], RICH_FORMAT_BUDGET, || Duration::from_millis(85), |f| read.push(f));
        assert!(read.is_empty());

        // 2) 私有 Window Station 集成验证：超时只跳过可选 HTML/RTF，文字和文件清单不受预算影响。
        run_in_private_winsta(
            "clipboard::borrow::tests::rich_format_budget_pure_logic_and_snapshot_fallback",
            || {
                let known = KnownFormats::get();
                let text_bytes = utf16_nul_bytes("主文字必须保留");
                let html_bytes = b"Version:0.9\r\n<b>html</b>\0".to_vec();
                let rtf_bytes = br"{\rtf1\ansi rtf}\0".to_vec();
                set_raw_formats(&[
                    (CF_UNICODETEXT.0 as u32, &text_bytes),
                    (known.html, &html_bytes),
                    (known.rtf, &rtf_bytes),
                ]);

                // 模拟读完 HTML 后已耗时 85 ms：保留文字与 HTML，跳过 RTF。
                let mut ticks = [Duration::from_millis(0), Duration::from_millis(85)].into_iter();
                let snap = capture_snapshot_with(MAX_SNAPSHOT_BYTES, RICH_FORMAT_BUDGET, || {
                    ticks.next().unwrap_or(Duration::from_millis(85))
                })
                .expect("snapshot with html only");
                let fmts: Vec<u32> = snap.entries.iter().map(|(f, _)| *f).collect();
                assert_eq!(fmts, vec![CF_UNICODETEXT.0 as u32, known.html]);

                // 模拟一开始就超 80 ms：主文字依然保留，HTML 与 RTF 均跳过。
                let snap = capture_snapshot_with(MAX_SNAPSHOT_BYTES, RICH_FORMAT_BUDGET, || {
                    Duration::from_millis(90)
                })
                .expect("snapshot with primary text only");
                let fmts: Vec<u32> = snap.entries.iter().map(|(f, _)| *f).collect();
                assert_eq!(fmts, vec![CF_UNICODETEXT.0 as u32]);
            },
        );
    }
}
