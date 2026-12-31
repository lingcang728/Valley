//! 桌面端纠错学习与胶囊撤销闭环（差分提取、防脏词护栏与稳定等待共用 `valley_text::learn`）：
//! 粘贴成功且开启「手动改词自动记住」时观察输入框 60 秒（约 2.5 秒内读不到刚粘贴的文字就放弃）。
//! 读到的输入框文字只在内存里，观察结束即丢弃。
//! 明确的词条更正立刻入词典，并在胶囊处弹出「已将 X 改为 Y」+「撤销」按钮（一键撤回，无需进二级菜单）；
//! 读音不像的是改措辞，不学；原词本身是常用词的只在整理时提醒，不硬替换；把替换结果改回去就忘掉那条。

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use tauri::{AppHandle, Emitter};
use valley_text::learn::{corrections_why, matches_frame, norm_nl, ImeWatch, PendingEdit};

static WATCH_SEQ: AtomicU64 = AtomicU64::new(0);
static CANCEL_SEQ: AtomicU64 = AtomicU64::new(0);

pub fn finish_watch() {
    WATCH_SEQ.fetch_add(1, Ordering::SeqCst);
}

pub fn cancel_watch() {
    CANCEL_SEQ.fetch_add(1, Ordering::SeqCst);
    finish_watch();
}

/// 学词诊断日志（只记原因和程序名，不记输入框内容）。
pub(crate) fn log_line(app: &AppHandle, msg: &str) {
    use std::io::Write;
    use tauri::Manager;
    let Ok(dir) = app.path().app_log_dir() else { return };
    let _ = std::fs::create_dir_all(&dir);
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(dir.join("learn.log")) {
        let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        let _ = writeln!(f, "{secs} {msg}");
    }
}

/// 在后台线程观察刚刚粘贴过的输入框。
pub fn start_watch(
    app: AppHandle,
    target_hwnd: isize,
    field: Vec<i32>,
    pasted: String,
    on_note: impl Fn(Note) + Send + 'static,
) {
    let pasted = norm_nl(&pasted);
    if pasted.trim().is_empty() {
        return;
    }
    let cancel_seq = CANCEL_SEQ.load(Ordering::SeqCst);
    let my_seq = WATCH_SEQ.fetch_add(1, Ordering::SeqCst) + 1;

    std::thread::Builder::new()
        .name("learn-watch".into())
        .spawn(move || {
            let Some(uia) = crate::win::Uia::new() else { log_line(&app, "无障碍接口不可用"); return };
            let Some(el) = uia.focused() else { log_line(&app, "找不到焦点控件"); return };
            let same_field = || {
                crate::win::foreground() == target_hwnd &&
                    uia.field_id().as_ref() == Some(&field)
            };
            let permitted = || CANCEL_SEQ.load(Ordering::SeqCst) == cancel_seq && crate::config::learning_enabled();
            let app_name = crate::win::exe_name(target_hwnd);
            if !permitted() { log_line(&app, &format!("学词已关或被取消 app={app_name}")); return; }
            if !same_field() || crate::win::field_id(&el).as_ref() != Some(&field) {
                log_line(&app, &format!("粘贴后焦点不在原输入框 app={app_name}"));
                return;
            }
            let original = pasted.trim().to_owned();
            let pasted = original.as_str();
            let length = pasted.encode_utf16().count();
            let limit = length + 640;
            let mut baseline = None;
            // 浏览器、Electron 的输入框粘贴后要过一会儿才把文字交给无障碍接口，给足约 2.5 秒。
            for _ in 0..38 {
                if !permitted() || WATCH_SEQ.load(Ordering::SeqCst) != my_seq { return; }
                if !same_field() { log_line(&app, &format!("找基线时离开了输入框 app={app_name}")); return; }
                for window in [Some(crate::win::EditWindow::Value), Some(crate::win::EditWindow::Editor),
                    crate::win::EditWindow::near_caret(&el, length)]
                    .into_iter().flatten() {
                    let Some(raw) = window.read(&el, limit) else { continue };
                    let before = norm_nl(&raw);
                    let Some((prefix, suffix)) = before.split_once(pasted) else { continue };
                    if suffix.contains(pasted) { continue; }
                    baseline = Some((window, prefix.to_owned(), suffix.to_owned(), before));
                    break;
                }
                if baseline.is_some() { break; }
                std::thread::sleep(Duration::from_millis(65));
            }
            let Some((window, prefix, suffix, before)) = baseline else {
                log_line(&app, &format!("读不到刚粘贴的文字 app={app_name}"));
                return;
            };
            let events = uia.text_events(&el);
            let mut ime = ImeWatch::new(crate::win::composition_text(&el));
            let start = Instant::now();
            let mut pending = PendingEdit::default();
            let mut seen = std::collections::HashSet::new();
            let mut misses = 0;
            let mut enter = crate::win::ENTER_AT.load(Ordering::Relaxed);
            let mut recorded = false;
            let mut ended = "60 秒到";
            let (mut n_ime, mut n_same, mut n_frame, mut n_read) = (0u32, 0u32, 0u32, 0u32);
            let mut record = |current: &str, after: &str| {
                let mut notes: Vec<Note> = Vec::new();
                let edits = match corrections_why(current, &prefix, &suffix, after) {
                    Ok(edits) => edits,
                    Err(why) => {
                        log_line(&app, &format!("改动未当作更正：{why} app={app_name}"));
                        Vec::new()
                    }
                };
                let mut receipts: Vec<crate::dict::UndoWordOp> = Vec::new();
                for edit in edits {
                    if !permitted() { return; }
                    let key = (crate::dict::norm_key(&edit.wrong), crate::dict::norm_key(&edit.right));
                    if !seen.insert(key) { continue; }
                    match crate::dict::record_correction(&edit.wrong, &edit.right, &app_name, edit.auto) {
                        Ok((true, Some(word), receipt)) => {
                            if let Some(r) = receipt.clone() {
                                receipts.push(r);
                            }
                            notes.push(Note {
                                text: format!("已将 {} 改为 {word}", edit.wrong),
                                undo: receipt.is_some().then(|| (edit.wrong.clone(), word)),
                                receipts: receipt.into_iter().collect(),
                            });
                        }
                        Ok((true, None, _)) => notes.push(Note::plain(format!("已记下 {} → {}，整理时会参考", edit.wrong, edit.right))),
                        Err(_) => { on_note(Note::plain("学词保存失败，请在词典中重试")); return; }
                        _ => {}
                    }
                }
                if !notes.is_empty() {
                    if let Ok(words) = crate::dict::get_words() {
                        let _ = app.emit("words-updated", words);
                    }
                    if notes.len() == 1 {
                        on_note(notes.remove(0));
                    } else {
                        on_note(Note {
                            text: format!("已记录 {} 处更正", notes.len()),
                            undo: None,
                            receipts,
                        });
                    }
                }
            };
            while start.elapsed() < Duration::from_secs(60) {
                let text_event = events.wait();
                if !permitted() { return; }
                if WATCH_SEQ.load(Ordering::SeqCst) != my_seq { ended = "开始了下一次听写"; break; }
                if !same_field() { ended = "离开了输入框"; break; }
                let key = crate::win::ENTER_AT.load(Ordering::Relaxed);
                let sent = key != enter;
                enter = key;
                let comp = crate::win::composition_text(&el);
                let live = ime.update(comp.clone(), text_event);
                let Some(raw) = window.read(&el, limit) else {
                    misses += 1;
                    if misses >= 3 { ended = "输入框读不到了"; break; }
                    continue;
                };
                misses = 0;
                n_read += 1;
                let mut after = norm_nl(&raw);
                if after.trim().is_empty() { ended = "输入框清空（多半已发送）"; break; }
                if live && after.contains(comp.as_str()) {
                    n_ime += 1;
                    pending.clear();
                    continue;
                }
                if sent && after.ends_with('\n') && !suffix.ends_with('\n') { after.pop(); }
                if after == before || !matches_frame(&after, &prefix, &suffix) {
                    if after == before { n_same += 1 } else { n_frame += 1 }
                    pending.clear();
                } else if pending.observe(after, start.elapsed()) {
                    recorded = true;
                    record(&original, &pending.text);
                }
            }
            if pending.waiting && permitted() {
                recorded = true;
                record(&original, &pending.text);
            }
            if !recorded {
                log_line(&app, &format!(
                    "观察结束没有改动（{ended}；读到 {n_read} 次，和粘贴时一样 {n_same}，改到粘贴段外 {n_frame}，输入法组字中 {n_ime}） app={app_name}"
                ));
            }
        })
        .ok();
}

/// 学词结果提示。`receipts` 为精确撤销凭据（支持单条与批量），胶囊上给「撤销」按钮。
#[derive(Clone, Debug)]
pub struct Note {
    pub text: String,
    pub undo: Option<(String, String)>,
    pub receipts: Vec<crate::dict::UndoWordOp>,
}

impl Note {
    pub fn plain(text: impl Into<String>) -> Self {
        Self { text: text.into(), undo: None, receipts: Vec::new() }
    }
}
