//! 剪贴板历史的电脑端：盯着系统剪贴板、记进共享的 `clips.sqlite3`，和手机互通时收发条目。
//! 不记的：密码管理器等标了「别记」的、山谷自己粘贴时临时借用的、Typeless 出字时经过的。
use std::io::{Read, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Mutex, OnceLock};
use std::thread::Thread;
use std::time::{Duration, Instant};

use serde::Serialize;
use tauri::{AppHandle, Emitter};
use valley_store::clips::{self, Clip, Clips, Delta};
use windows::core::w;
use windows::Win32::Foundation::HGLOBAL;
use windows::Win32::System::DataExchange::*;
use windows::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};
use windows::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId;

use crate::{config, win};

mod borrow;
pub use borrow::{copy_to_clipboard, open_clipboard_retry, paste_text_fast, set_clipboard_retry};

type Result<T> = std::result::Result<T, String>;

/// 山谷自己最后一次写剪贴板之后的序号。
static OWN: AtomicU32 = AtomicU32::new(0);
/// Typeless 正要粘贴时的剪贴板序号，0 是没有。
static TYPELESS: AtomicU32 = AtomicU32::new(0);
static WATCHER: OnceLock<Thread> = OnceLock::new();
/// 这几分钟电脑剪贴板里出现过的文字。OPPO 互联这类软件会把它们搬到手机，
/// 手机以为是用户复制的又送回来；对着这张单子认出来。
static PASSED: Mutex<Vec<Passed>> = Mutex::new(Vec::new());
const ECHO: Duration = Duration::from_secs(180);

struct Passed {
    key: String,
    /// 听写出的字，不算用户复制的。
    said: bool,
    at: Instant,
}

/// 手机刚复制的，多久以内才直接放进系统剪贴板。
const FRESH_MS: i64 = 10 * 60 * 1000;

/// 刚才那次写入是山谷自己借用剪贴板，不算用户复制的。
pub fn mark_own() {
    OWN.store(win::clipboard_seq(), Ordering::Release);
}

/// 搬来搬去换行和首尾空白可能变，认的时候不看这些。
fn key(text: &str) -> String {
    clips::id_of("text", text.replace("\r\n", "\n").trim().as_bytes())
}

pub fn passing(text: &str, said: bool) {
    let mut list = PASSED.lock().unwrap_or_else(|e| e.into_inner());
    list.retain(|p| p.at.elapsed() < ECHO);
    list.push(Passed { key: key(text), said, at: Instant::now() });
}

/// 刚在电脑剪贴板里出现过吗；Some(true) 是听写出的字。
fn passed(text: &str) -> Option<bool> {
    let list = PASSED.lock().unwrap_or_else(|e| e.into_inner());
    let key = key(text);
    let mut hits = list.iter().filter(|p| p.key == key && p.at.elapsed() < ECHO).peekable();
    hits.peek()?;
    Some(hits.any(|p| p.said))
}

/// 键盘钩子里调用：只记序号、叫醒监听线程，不碰剪贴板。
pub fn typeless_pasting() {
    TYPELESS.store(win::clipboard_seq(), Ordering::Release);
    if let Some(t) = WATCHER.get() {
        t.unpark();
    }
}

/// 剪贴板里是 Typeless 出的字：记住它；已经误记进历史的那条去掉。
fn typeless_said(added: Option<&str>) -> Result<bool> {
    let text = open_clipboard_retry()?.get_text().map_err(|e| e.to_string())?;
    passing(&text, true);
    let Some(id) = added.filter(|id| *id == clips::id_of("text", text.as_bytes())) else { return Ok(false) };
    store()?.delete(id)?;
    Ok(true)
}

/// 手机送来的里面，哪些是电脑剪贴板的回声。返回 (回声的编号, 其中该删掉的编号)：
/// 电脑自己没记的（听写的字、别的软件说了别记的）不该从手机绕回来。
fn echoes(rows: &[Clip], known: impl Fn(&str) -> bool) -> (Vec<String>, Vec<String>) {
    let hit: Vec<String> = rows.iter().filter(|c| c.kind == "text" && !c.gone && passed(&c.body).is_some()).map(|c| c.id.clone()).collect();
    let drop = hit.iter().filter(|id| !known(id)).cloned().collect();
    (hit, drop)
}

fn store() -> Result<Clips> {
    Clips::open(&config::dir(), &config::identity().1)
}

pub fn start(app: AppHandle) {
    std::thread::Builder::new()
        .name("clips".into())
        .spawn(move || {
            let _ = WATCHER.set(std::thread::current());
            let mut seen = win::clipboard_seq();
            // 最近一次新记下的：(序号, 编号)。
            let mut added: Option<(u32, String)> = None;
            loop {
                std::thread::park_timeout(Duration::from_millis(300));
                let now = win::clipboard_seq();
                let typeless = TYPELESS.swap(0, Ordering::AcqRel);
                if typeless != 0 && typeless == now {
                    seen = now;
                    let id = added.as_ref().filter(|(s, _)| *s == now).map(|(_, id)| id.as_str());
                    match typeless_said(id) {
                        Ok(true) => {
                            let _ = app.emit("clips-changed", ());
                        }
                        Ok(false) => {}
                        Err(e) => eprintln!("{e}"),
                    }
                    continue;
                }
                if now == seen {
                    continue;
                }
                // 一次复制会分几步写好几种格式，等它停下来再读。
                std::thread::sleep(Duration::from_millis(90));
                if win::clipboard_seq() != now || TYPELESS.load(Ordering::Acquire) == now {
                    continue;
                }
                seen = now;
                if !config::get().clip_history || OWN.load(Ordering::Acquire) == now || hush() {
                    continue;
                }
                match capture() {
                    Ok(Some((c, new))) => {
                        crate::phone::nudge();
                        added = new.then_some((now, c.id));
                        let _ = app.emit("clips-changed", ());
                    }
                    Ok(None) => {}
                    Err(e) => eprintln!("{e}"),
                }
            }
        })
        .ok();
}

/// 来源说了别记，或者是 Typeless 出字时经过剪贴板。
fn hush() -> bool {
    unsafe {
        for name in [w!("ExcludeClipboardContentFromMonitorProcessing"), w!("Clipboard Viewer Ignore")] {
            if IsClipboardFormatAvailable(RegisterClipboardFormatW(name)).is_ok() {
                return true;
            }
        }
        let allow = RegisterClipboardFormatW(w!("CanIncludeInClipboardHistory"));
        if IsClipboardFormatAvailable(allow).is_ok() && OpenClipboard(None).is_ok() {
            let no = GetClipboardData(allow).is_ok_and(|h| {
                let mem = HGLOBAL(h.0);
                let p = GlobalLock(mem) as *const u32;
                let no = !p.is_null() && GlobalSize(mem) >= 4 && p.read_unaligned() == 0;
                let _ = GlobalUnlock(mem);
                no
            });
            let _ = CloseClipboard();
            if no {
                return true;
            }
        }
        let Ok(owner) = GetClipboardOwner() else { return false };
        let mut pid = 0;
        GetWindowThreadProcessId(owner, Some(&mut pid));
        if !win::exe_name_by_pid(pid).eq_ignore_ascii_case("typeless.exe") {
            return false;
        }
    }
    // 可能是它出的字，也可能是它用完放回的原内容，都别从手机绕回来。
    if let Ok(text) = open_clipboard_retry().map_err(String::from).and_then(|mut cb| cb.get_text().map_err(|e| e.to_string())) {
        passing(&text, false);
    }
    true
}

/// 返回记下的那条，以及历史里原来有没有它（没有是 true）。
fn capture() -> Result<Option<(Clip, bool)>> {
    let mut cb = open_clipboard_retry()?;
    // Word、Excel 会同时放文字和截图，有文字就只要文字。
    if let Ok(text) = cb.get_text() {
        if passed(&text) == Some(true) {
            return Ok(None);
        }
        passing(&text, false);
        let s = store()?;
        let new = s.get(&clips::id_of("text", text.as_bytes()))?.is_none_or(|c| c.gone);
        return Ok(s.add_text(&text)?.map(|c| (c, new)));
    }
    if let Ok(files) = cb.get().file_list() {
        // 在文件夹里复制一张图，也当图片。
        let [file] = &files[..] else { return Ok(None) };
        let size = std::fs::metadata(file).map(|m| m.len()).unwrap_or(0);
        if size == 0 || size > clips::MAX_IMAGE as u64 {
            return Ok(None);
        }
        let data = std::fs::read(file).map_err(|e| e.to_string())?;
        let Some(mime) = mime_of(&data) else { return Ok(None) };
        let Ok((_, w, h)) = decode(&data) else { return Ok(None) };
        return Ok(store()?.add_image(&data, mime, w, h)?.map(|c| (c, false)));
    }
    let Ok(img) = cb.get_image() else { return Ok(None) };
    drop(cb);
    let (w, h) = (img.width as u32, img.height as u32);
    Ok(store()?.add_image(&encode(&img.bytes, w, h)?, "image/png", w, h)?.map(|c| (c, false)))
}

fn mime_of(b: &[u8]) -> Option<&'static str> {
    if b.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("image/png")
    } else if b.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some("image/jpeg")
    } else {
        None
    }
}

/// 截图大多不透明，去掉透明通道能小一截。
fn encode(rgba: &[u8], w: u32, h: u32) -> Result<Vec<u8>> {
    let opaque = rgba.chunks_exact(4).all(|p| p[3] == 255);
    let rgb: Vec<u8>;
    let data = if opaque {
        rgb = rgba.chunks_exact(4).flat_map(|p| [p[0], p[1], p[2]]).collect();
        &rgb[..]
    } else {
        rgba
    };
    let mut out = Vec::new();
    let mut e = png::Encoder::new(&mut out, w, h);
    e.set_color(if opaque { png::ColorType::Rgb } else { png::ColorType::Rgba });
    e.set_depth(png::BitDepth::Eight);
    e.set_compression(png::Compression::Fast);
    let mut writer = e.write_header().map_err(|e| e.to_string())?;
    writer.write_image_data(data).map_err(|e| e.to_string())?;
    drop(writer);
    Ok(out)
}

fn decode(data: &[u8]) -> Result<(Vec<u8>, u32, u32)> {
    const SIDE: usize = 16_384;
    if mime_of(data) == Some("image/jpeg") {
        use zune_jpeg::zune_core::{bytestream::ZCursor, colorspace::ColorSpace, options::DecoderOptions};
        let opts = DecoderOptions::default().set_max_width(SIDE).set_max_height(SIDE).jpeg_set_out_colorspace(ColorSpace::RGBA);
        let mut d = zune_jpeg::JpegDecoder::new_with_options(ZCursor::new(data), opts);
        let px = d.decode().map_err(|e| format!("图片打不开：{e}"))?;
        let (w, h) = d.dimensions().ok_or("图片打不开")?;
        return Ok((px, w as u32, h as u32));
    }
    let mut d = png::Decoder::new(std::io::Cursor::new(data));
    d.set_transformations(png::Transformations::normalize_to_color8() | png::Transformations::ALPHA);
    let mut r = d.read_info().map_err(|e| format!("图片打不开：{e}"))?;
    let (w, h) = (r.info().width, r.info().height);
    if w as usize > SIDE || h as usize > SIDE {
        return Err("图片太大".into());
    }
    let mut buf = vec![0; r.output_buffer_size().ok_or("图片太大")?];
    let info = r.next_frame(&mut buf).map_err(|e| format!("图片打不开：{e}"))?;
    buf.truncate(info.buffer_size());
    if info.color_type == png::ColorType::GrayscaleAlpha {
        buf = buf.chunks_exact(2).flat_map(|p| [p[0], p[0], p[0], p[1]]).collect();
    }
    Ok((buf, w, h))
}

/// 放进系统剪贴板，接着就能 Ctrl+V。
fn place(s: &Clips, c: &Clip) -> Result<()> {
    let mut cb = open_clipboard_retry()?;
    if c.kind == "image" {
        let data = std::fs::read(s.file(&c.id)).map_err(|_| "图片文件不在了")?;
        let (px, w, h) = decode(&data)?;
        cb.set_image(arboard::ImageData { width: w as usize, height: h as usize, bytes: px.into() }).map_err(|e| e.to_string())?;
        drop(cb);
        // 再附一个真实文件，这样在文件夹里、只认文件的软件里也能粘贴。附不上也不耽误贴图。
        if let Ok(p) = as_file(c, &data) {
            let _ = also_files(&[p]);
        }
    } else {
        set_clipboard_retry(&mut cb, &c.body)?;
        drop(cb);
    }
    mark_own();
    Ok(())
}

/// 图片在历史里没有扩展名，粘贴用的另抄一份到临时目录，隔天清掉。
fn as_file(c: &Clip, data: &[u8]) -> std::io::Result<PathBuf> {
    let dir = std::env::temp_dir().join("valley-clips");
    std::fs::create_dir_all(&dir)?;
    for f in std::fs::read_dir(&dir)?.flatten() {
        if f.metadata().and_then(|m| m.modified()).is_ok_and(|t| t.elapsed().is_ok_and(|e| e.as_secs() > 86_400)) {
            let _ = std::fs::remove_file(f.path());
        }
    }
    let p = dir.join(format!("image-{}.{}", &c.id[..8], if c.mime == "image/png" { "png" } else { "jpg" }));
    std::fs::write(&p, data)?;
    Ok(p)
}

/// 在剪贴板现有内容旁边加一份文件清单。
fn also_files(paths: &[PathBuf]) -> Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows::Win32::Foundation::{GlobalFree, HANDLE};
    use windows::Win32::System::Memory::{GlobalAlloc, GMEM_MOVEABLE};
    use windows::Win32::System::Ole::CF_HDROP;
    use windows::Win32::UI::Shell::DROPFILES;
    let mut names: Vec<u16> = paths.iter().flat_map(|p| p.as_os_str().encode_wide().chain([0])).collect();
    names.push(0);
    let head = std::mem::size_of::<DROPFILES>();
    unsafe {
        let mem = GlobalAlloc(GMEM_MOVEABLE, head + names.len() * 2).map_err(|e| e.to_string())?;
        let p = GlobalLock(mem) as *mut u8;
        if p.is_null() {
            let _ = GlobalFree(Some(mem));
            return Err("内存不够".into());
        }
        (p as *mut DROPFILES).write_unaligned(DROPFILES { pFiles: head as u32, fWide: true.into(), ..Default::default() });
        std::ptr::copy_nonoverlapping(names.as_ptr() as *const u8, p.add(head), names.len() * 2);
        let _ = GlobalUnlock(mem);
        let mut done = Err("剪贴板打不开".to_string());
        if OpenClipboard(None).is_ok() {
            done = SetClipboardData(CF_HDROP.0 as u32, Some(HANDLE(mem.0))).map(|_| ()).map_err(|e| e.to_string());
            let _ = CloseClipboard();
        }
        // 放进去以后归系统管，没放成才自己释放。
        if done.is_err() {
            let _ = GlobalFree(Some(mem));
        }
        done
    }
}

/// 把真实文件放进剪贴板；只有一张图时同时放图片，只认图片的软件也能贴。
pub fn put_files(paths: &[PathBuf]) -> Result<()> {
    if paths.is_empty() {
        return Err("文件不在了".into());
    }
    let mut cb = open_clipboard_retry()?;
    let one = match paths {
        [p] if std::fs::metadata(p).is_ok_and(|m| m.len() <= clips::MAX_IMAGE as u64) => std::fs::read(p).ok().filter(|d| mime_of(d).is_some()).and_then(|d| decode(&d).ok()),
        _ => None,
    };
    if let Some((px, w, h)) = one {
        cb.set_image(arboard::ImageData { width: w as usize, height: h as usize, bytes: px.into() }).map_err(|e| e.to_string())?;
        drop(cb);
        also_files(paths)?;
    } else {
        // arboard 写文件清单不清旧内容，不先清掉，上一张图会和这批文件一起留着。
        cb.clear().map_err(|e| e.to_string())?;
        cb.set().file_list(paths).map_err(|e| e.to_string())?;
        drop(cb);
    }
    mark_own();
    Ok(())
}

// ------------------------------------------------------------------ 和手机互通

#[derive(Serialize)]
struct Opening {
    on: bool,
    #[serde(flatten)]
    manifest: clips::Manifest,
}

/// 一趟：清单 → 手机送来的（含图片）→ 手机想要的（含图片）。
pub fn serve(app: &AppHandle, io: &mut (impl Read + Write)) -> Result<()> {
    let cfg = config::get();
    let on = cfg.clip_history && cfg.clip_sync;
    let s = store()?;
    let manifest = if on { s.manifest()? } else { Default::default() };
    crate::lan::send(io, &Opening { on, manifest })?;
    if !on {
        return Ok(());
    }
    let input: Delta = crate::lan::receive(io, crate::lan::MAX)?;
    Clips::check(&input)?;
    for c in input.rows.iter().filter(|c| c.kind == "image" && !c.gone) {
        let mut part = std::fs::File::create(s.file(&format!("{}.part", c.id))).map_err(|e| e.to_string())?;
        let n = std::io::copy(&mut io.take(c.bytes as u64), &mut part).map_err(|e| e.to_string())?;
        if n != c.bytes as u64 {
            return Err("图片没传完".into());
        }
    }
    let want = input.want.clone();
    let (echo, drop) = echoes(&input.rows, |id| matches!(s.get(id), Ok(Some(c)) if !c.gone));
    let changed = s.merge(input)?;
    for id in &drop {
        s.delete(id)?;
    }
    // 删掉的回声这一趟就告诉手机，它那边跟着去掉。
    let reply = s.answer(&[want, drop].concat())?;
    crate::lan::send(io, &reply)?;
    for c in reply.rows.iter().filter(|c| c.kind == "image" && !c.gone) {
        let mut f = std::fs::File::open(s.file(&c.id)).map_err(|e| e.to_string())?;
        std::io::copy(&mut f, io).map_err(|e| e.to_string())?;
    }
    io.flush().map_err(|e| e.to_string())?;
    if !changed.is_empty() {
        // 手机上刚复制的直接能粘贴；旧的只进历史，不动正在用的剪贴板。
        if let Some(c) = s.latest()?.filter(|l| valley_store::now_ms() - l.at < FRESH_MS && !echo.contains(&l.id) && changed.iter().any(|c| c.id == l.id && c.at == l.at)) {
            match place(&s, &c) {
                Ok(()) if c.kind == "image" => crate::tell(app, "手机图片已复制，直接粘贴就行".into()),
                Ok(()) => {}
                Err(e) => eprintln!("手机复制的内容没能放进剪贴板：{e}"),
            }
        }
        let _ = app.emit("clips-changed", ());
    }
    Ok(())
}

// ------------------------------------------------------------------ 界面

#[derive(Serialize)]
pub struct Item {
    id: String,
    kind: String,
    /// 列表里只给开头一截，复制时按编号取全文。
    text: String,
    chars: usize,
    w: u32,
    h: u32,
    at: i64,
    mine: bool,
    pinned: bool,
}

#[tauri::command]
pub async fn clip_list(query: String, offset: usize, limit: usize) -> Result<Vec<Item>> {
    let me = config::identity().1;
    Ok(store()?
        .list(&query, offset, limit.min(200))?
        .into_iter()
        .map(|c| Item {
            chars: c.body.chars().count(),
            text: c.body.chars().take(1200).collect(),
            mine: c.device == me,
            id: c.id,
            kind: c.kind,
            w: c.w,
            h: c.h,
            at: c.at,
            pinned: c.pinned,
        })
        .collect())
}

fn find(s: &Clips, id: &str) -> Result<Clip> {
    s.get(id)?.filter(|c| !c.gone).ok_or("这一条已经不在了".into())
}

#[tauri::command]
pub async fn clip_image(id: String) -> Result<tauri::ipc::Response> {
    let s = store()?;
    let c = find(&s, &id)?;
    Ok(tauri::ipc::Response::new(std::fs::read(s.file(&c.id)).map_err(|_| "图片文件不在了")?))
}

#[tauri::command]
pub async fn clip_copy(id: String) -> Result<()> {
    let s = store()?;
    place(&s, &find(&s, &id)?)
}

#[tauri::command]
pub async fn clip_pin(app: AppHandle, id: String, on: bool) -> Result<()> {
    store()?.pin(&id, on)?;
    let _ = app.emit("clips-changed", ());
    Ok(())
}

#[tauri::command]
pub async fn clip_delete(app: AppHandle, id: String) -> Result<()> {
    store()?.delete(&id)?;
    let _ = app.emit("clips-changed", ());
    Ok(())
}

#[tauri::command]
pub async fn clip_clear(app: AppHandle) -> Result<usize> {
    let n = store()?.clear()?;
    let _ = app.emit("clips-changed", ());
    Ok(n)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn echoes_from_the_phone_are_recognised() {
        let row = |body: &str| Clip { id: clips::id_of("text", body.as_bytes()), kind: "text".into(), body: body.into(), ..Default::default() };
        passing("回声测试·听写的", true);
        passing("回声测试·复制的\r\n第二行", false);
        let rows = [row("回声测试·听写的"), row("回声测试·复制的\n第二行"), row("回声测试·手机上真复制的")];
        let (echo, drop) = echoes(&rows, |id| id == rows[1].id);
        assert_eq!(echo, [rows[0].id.clone(), rows[1].id.clone()]);
        assert_eq!(drop, [rows[0].id.clone()]);
        assert_eq!(passed("回声测试·听写的"), Some(true));
        assert_eq!(passed("回声测试·复制的\n第二行"), Some(false));
    }

    #[test]
    fn png_roundtrip_keeps_pixels() {
        for alpha in [255, 90] {
            let px: Vec<u8> = (0..4 * 6).flat_map(|i| [i as u8 * 9, 20, 200, alpha]).collect();
            let data = encode(&px, 4, 6).unwrap();
            assert_eq!(mime_of(&data), Some("image/png"));
            assert_eq!(decode(&data).unwrap(), (px, 4, 6));
        }
        assert!(decode(b"\xFF\xD8\xFFnope").is_err());
    }
}
