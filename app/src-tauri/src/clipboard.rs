//! Windows 回填。借鉴 Hex 的代次保护和 Win+V 排除策略，见 docs/licenses/hex-runtime.md。
//! 所有权、序号与写入必须在同一次 OpenClipboard 内检查，不在 UIA 或等待按键时持有它。

use crate::win;
use clipboard_win::{formats::*, raw, Clipboard, EnumFormats};
use std::sync::{atomic::Ordering, LazyLock, Mutex};
use std::time::Duration;

const RESTORE_DELAY: Duration = Duration::from_millis(500);
const MAX_SNAPSHOT: usize = 8 * 1024 * 1024;
const CHANGED: &str = "剪贴板已变化，未写入";
const UNSUPPORTED: &str = "已保留原剪贴板，请手动复制";

/// 连续两次粘贴若中途没有别的复制，第二次仍还原第一次之前的内容。
#[derive(Default)]
struct Restore<S> {
    generation: u64,
    pending: Option<(u32, S)>,
}

impl<S> Restore<S> {
    fn holds(&self, seq: u32) -> bool {
        self.pending.as_ref().is_some_and(|(mark, _)| *mark == seq)
    }

    fn register(&mut self, before: u32, after: u32, snapshot: S) -> u64 {
        self.generation = self.generation.wrapping_add(1);
        match &mut self.pending {
            Some((seq, _)) if *seq == before => *seq = after,
            _ => self.pending = Some((after, snapshot)),
        }
        self.generation
    }

    fn keep(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.pending = None;
    }

    fn take(&mut self, generation: u64, seq: u32) -> Option<S> {
        if self.generation != generation {
            return None;
        }
        self.pending
            .take()
            .and_then(|(mark, saved)| (mark == seq).then_some(saved))
    }
}

// 只短暂保存能按原格式还原的 HGLOBAL 数据。不要反序列化剪贴板内容、解析路径或打开所指文件。
type Snapshot = Vec<(u32, Vec<u8>)>;
static RESTORE: LazyLock<Mutex<Restore<Snapshot>>> = LazyLock::new(Default::default);

fn supported(format: u32, name: Option<&str>) -> bool {
    match format {
        CF_UNICODETEXT | CF_LOCALE | CF_TEXT | CF_OEMTEXT | CF_DIB | CF_DIBV5 | CF_HDROP => true,
        0xc000..=0xffff => matches!(
            name,
            Some("HTML Format" | "Rich Text Format" | "PNG" | "Preferred DropEffect")
        ),
        _ => false,
    }
}

fn snapshot() -> Option<Snapshot> {
    // EnumClipboardFormats 还会枚举系统合成格式。GetLastError 区分正常结束与读取失败。
    use windows::Win32::Foundation::{GetLastError, ERROR_SUCCESS};
    let mut formats = Vec::with_capacity(17);
    for id in EnumFormats::new().take(17) {
        formats.push(id);
    }
    if formats.len() > 16 || unsafe { GetLastError() } != ERROR_SUCCESS {
        return None;
    }
    if formats.contains(&CF_DIB) || formats.contains(&CF_DIBV5) {
        // Windows 会由 DIB 合成 HBITMAP，它不是可复制的内存块。
        formats.retain(|&id| id != CF_BITMAP);
    }
    if formats.iter().any(|&id| {
        let name = (id >= 0xc000).then(|| raw::format_name_big(id)).flatten();
        !supported(id, name.as_deref())
    }) {
        return None;
    }
    bounded_read(
        formats,
        |id| Some(raw::size(id)?.get()),
        |id, bytes| raw::get(id, bytes).ok(),
    )
}

fn bounded_read(
    formats: Vec<u32>,
    mut size: impl FnMut(u32) -> Option<usize>,
    mut read: impl FnMut(u32, &mut [u8]) -> Option<usize>,
) -> Option<Snapshot> {
    let mut budget = MAX_SNAPSHOT;
    let mut sizes = Vec::with_capacity(formats.len());
    for id in formats {
        let len = size(id)?;
        budget = budget.checked_sub(len)?;
        sizes.push((id, len));
    }
    let mut saved = Vec::new();
    for (id, len) in sizes {
        let mut bytes = vec![0; len];
        if read(id, &mut bytes)? != len {
            return None;
        }
        saved.push((id, bytes));
    }
    Some(saved)
}

fn restore_locked(snapshot: &Snapshot) {
    if raw::empty().is_err() {
        return;
    }
    for (id, bytes) in snapshot {
        // 某种格式恢复失败仍要尝试其余格式，例如 HTML 的纯文本版本。
        let _ = raw::set_without_clear(*id, bytes);
    }
}

fn owner() -> isize {
    win::ORB_HWND.load(Ordering::Acquire)
}

fn ours() -> bool {
    raw::get_owner().is_some_and(|window| window.as_ptr() as isize == owner())
}

fn open(attempts: usize) -> Option<Clipboard> {
    let hwnd = owner();
    if hwnd == 0 {
        return None;
    }
    Clipboard::new_attempts_for(hwnd as _, attempts).ok()
}

fn temporary_text(text: &str) -> Result<(), &'static str> {
    const FAILED: &str = "剪贴板写入失败";
    let cloud = raw::register_format("CanUploadToCloudClipboard").ok_or(FAILED)?;
    let history = raw::register_format("CanIncludeInClipboardHistory").ok_or(FAILED)?;
    let utf16: Vec<_> = text
        .encode_utf16()
        .chain([0])
        .flat_map(u16::to_le_bytes)
        .collect();
    raw::empty().map_err(|_| FAILED)?;
    raw::set_without_clear(cloud.get(), &[0; 4]).map_err(|_| FAILED)?;
    raw::set_without_clear(history.get(), &[0; 4]).map_err(|_| FAILED)?;
    raw::set_without_clear(CF_UNICODETEXT, &utf16).map_err(|_| FAILED)
}

fn stage(text: &str, before: u32) -> Result<(u64, u32), &'static str> {
    let mut restore = RESTORE.lock().unwrap_or_else(|e| e.into_inner());
    let clipboard = open(5).ok_or("剪贴板忙，请手动复制")?;
    if before == 0 || win::clipboard_seq() != before {
        return Err(CHANGED);
    }
    let saved = if restore.holds(before) && ours() {
        // 当前仍是上一次临时文本，不重复读取，也不把它当成要还原的内容。
        Vec::new()
    } else {
        restore.keep();
        snapshot().ok_or(UNSUPPORTED)?
    };
    if win::clipboard_seq() != before {
        return Err(CHANGED);
    }
    if let Err(reason) = temporary_text(text) {
        if win::clipboard_seq() != before && ours() {
            restore_locked(restore.pending.as_ref().map_or(&saved, |(_, old)| old));
            restore.keep();
        }
        return Err(reason);
    }
    // CloseClipboard 可能补出合成格式并推进序号；关闭后还要核对所有者。
    drop(clipboard);
    let after = win::clipboard_seq();
    if after == 0 || !ours() {
        restore.keep();
        return Err(CHANGED);
    }
    Ok((restore.register(before, after, saved), after))
}

fn restore(generation: u64) {
    let mut state = RESTORE.lock().unwrap_or_else(|e| e.into_inner());
    if state.generation != generation {
        return;
    }
    let Some(_clipboard) = open(30) else {
        state.keep();
        return;
    };
    if let Some(saved) = state.take(generation, win::clipboard_seq()) {
        if ours() {
            restore_locked(&saved);
        }
    }
}

pub(super) fn paste(text: &str, valid: impl Fn() -> bool) -> Result<(), &'static str> {
    let before = win::clipboard_seq();
    if text.trim().is_empty() || text.contains('\0') || !valid() {
        return Err("目标已变化，未写入");
    }
    let (generation, inserted) = stage(text, before)?;
    std::thread::sleep(Duration::from_millis(12));
    if !valid() || win::clipboard_seq() != inserted || !ours() || !win::send_paste() {
        restore(generation);
        return Err("目标已变化或粘贴失败");
    }
    let delayed = move || {
        std::thread::sleep(RESTORE_DELAY);
        restore(generation);
    };
    if std::thread::Builder::new()
        .name("cb-restore".into())
        .spawn(delayed)
        .is_err()
    {
        delayed();
    }
    Ok(())
}

/// 只有用户点“复制”才常驻。与自动恢复串行，过期的结果卡不能覆盖新内容。
pub(super) fn copy(text: &str, valid: impl FnOnce() -> bool) -> bool {
    let mut restore = RESTORE.lock().unwrap_or_else(|e| e.into_inner());
    if text.is_empty() || text.contains('\0') {
        return false;
    }
    let Ok(mut cb) = arboard::Clipboard::new() else {
        return false;
    };
    let writer = cb.set();
    if !valid() || writer.text(text).is_err() {
        return false;
    }
    restore.keep();
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rapid_pastes_and_superseded_timers_restore_only_the_first_snapshot() {
        let mut state = Restore::<&str>::default();
        let a = state.register(8, 9, "original");
        let b = state.register(9, 10, "temporary");
        assert_eq!(state.take(a, 10), None);
        assert_eq!(state.take(b, 10), Some("original"));
        assert_eq!(state.take(b, 10), None);
    }

    #[test]
    fn external_and_explicit_copy_win_even_if_the_text_is_identical() {
        let mut state = Restore::<&str>::default();
        let a = state.register(7, 8, "before");
        assert_eq!(state.take(a, 9), None);
        let b = state.register(9, 10, "first");
        let c = state.register(12, 13, "user copied");
        assert_eq!(state.take(b, 13), None);
        assert_eq!(state.take(c, 13), Some("user copied"));
        let d = state.register(13, 14, "before manual copy");
        state.keep();
        assert_eq!(state.take(d, 14), None);
    }

    #[test]
    fn snapshots_are_bounded_in_total_and_never_accept_truncation() {
        let ids = vec![CF_UNICODETEXT, CF_DIB];
        assert!(bounded_read(
            ids.clone(),
            |_| Some(MAX_SNAPSHOT / 2 + 1),
            |_, _| panic!("oversized content must not be read")
        )
        .is_none());
        assert!(bounded_read(ids.clone(), |_| Some(10), |_, _| Some(9)).is_none());
        let data = bounded_read(
            ids,
            |_| Some(2),
            |id, bytes| {
                bytes.copy_from_slice(&[id as u8, 0]);
                Some(2)
            },
        )
        .unwrap();
        assert_eq!(data, [(CF_UNICODETEXT, vec![13, 0]), (CF_DIB, vec![8, 0])]);
        assert_eq!(bounded_read(vec![], |_| None, |_, _| None), Some(vec![]));
    }

    #[test]
    fn private_formats_and_handle_types_are_not_read_as_bytes() {
        for format in [CF_BITMAP, CF_PALETTE, CF_METAFILEPICT, CF_PRIVATEFIRST] {
            assert!(!supported(format, None));
        }
        assert!(!supported(0xc001, Some("Private")));
        assert!(!supported(0xc002, Some("CanIncludeInClipboardHistory")));
        assert!(supported(0xc003, Some("HTML Format")));
        assert!(supported(CF_UNICODETEXT, None));
    }
}
