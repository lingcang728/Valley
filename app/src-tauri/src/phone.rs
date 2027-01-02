//! 和配对的手机来往的文件、照片、通知，都走局域网那条固定证书的直连。
//! - 手机从相册分享过来：落成真实文件，整批放进剪贴板，到期自动删；
//! - 手机在家时保持一条连接（`link`），由电脑发话：看照片、发文件、提醒手机来取剪贴板；
//! - 手机通知：只弹 Windows 通知，不存。
//!
//! 收文件参考 LocalSend：先看清单，回答缺哪几个，断了下次只补缺的。
use std::collections::HashSet;
use std::io::{BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{sync_channel, Receiver, RecvTimeoutError, SyncSender};
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tauri::{AppHandle, Emitter, Manager};
use valley_store::now_ms;

use crate::{clipboard, config, lan};

type Result<T> = std::result::Result<T, String>;

const MOST: usize = 200;
const FILE_MAX: u64 = 4 << 30;
const PHOTO_MAX: u64 = 300 << 20;
/// 隔这么久没事就问一声，手机那边 5 分钟没动静会当断了。
const BEAT: Duration = Duration::from_secs(120);

fn hold<T>(m: &'static Mutex<T>) -> MutexGuard<'static, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}
fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

// ------------------------------------------------------------------ 收件

#[derive(Serialize, Deserialize, Clone)]
pub struct Item {
    name: String,
    bytes: u64,
}

/// 收到的一批。目录记绝对路径：以后换了存放位置，旧的照样找得到、删得掉。
#[derive(Serialize, Deserialize, Clone)]
pub struct Batch {
    id: String,
    at: i64,
    dir: PathBuf,
    files: Vec<Item>,
}

impl Batch {
    fn paths(&self) -> Vec<PathBuf> {
        self.files.iter().map(|f| self.dir.join(&f.name)).filter(|p| p.exists()).collect()
    }
}

/// 读改写收件清单都要拿着它。
static INBOX: Mutex<()> = Mutex::new(());

fn index() -> PathBuf {
    config::dir().join("inbox.json")
}
fn load() -> Vec<Batch> {
    std::fs::read(index()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}
fn save(all: &[Batch]) -> Result<()> {
    let tmp = index().with_extension("tmp");
    std::fs::write(&tmp, serde_json::to_vec(all).map_err(err)?).and_then(|_| std::fs::rename(&tmp, index())).map_err(err)
}

/// 收到的东西放哪：设置里选的，没选就是「下载\Valley」。
fn root() -> Result<PathBuf> {
    let set = config::get().inbox_dir;
    if !set.trim().is_empty() {
        return Ok(PathBuf::from(set));
    }
    use windows::Win32::System::Com::CoTaskMemFree;
    use windows::Win32::UI::Shell::{FOLDERID_Downloads, SHGetKnownFolderPath, KF_FLAG_DEFAULT};
    unsafe {
        let p = SHGetKnownFolderPath(&FOLDERID_Downloads, KF_FLAG_DEFAULT, None).map_err(err)?;
        let s = p.to_string().map_err(err);
        CoTaskMemFree(Some(p.0 as *const _));
        Ok(PathBuf::from(s?).join("Valley"))
    }
}

/// 手机给的文件名只当名字用：去掉路径和 Windows 不许的字符。
fn clean(name: &str) -> String {
    let s: String = name.chars().map(|c| if c.is_control() || r#"<>:"/\|?*"#.contains(c) { '_' } else { c }).collect();
    let s = s.trim().trim_end_matches(['.', ' ']);
    let (stem, ext) = match s.rsplit_once('.') {
        Some((a, b)) if !a.is_empty() && b.len() <= 12 => (a, format!(".{b}")),
        _ => (s, String::new()),
    };
    let stem: String = stem.chars().take(100).collect();
    let base = stem.split('.').next().unwrap_or("").trim().to_ascii_uppercase();
    let device = matches!(base.as_str(), "CON" | "PRN" | "AUX" | "NUL") || (base.len() == 4 && (base.starts_with("COM") || base.starts_with("LPT")) && base.as_bytes()[3].is_ascii_digit());
    if stem.is_empty() { format!("file{ext}") } else if device { format!("_{stem}{ext}") } else { format!("{stem}{ext}") }
}

/// 同名的加 -2、-3；大小写不同在 Windows 上也算同名。
fn distinct(name: String, used: &mut HashSet<String>) -> String {
    let (stem, ext) = name.rsplit_once('.').map_or((name.as_str(), String::new()), |(a, b)| (a, format!(".{b}")));
    let mut out = name.clone();
    let mut n = 2;
    while !used.insert(out.to_lowercase()) {
        out = format!("{stem}-{n}{ext}");
        n += 1;
    }
    out
}

/// 新开一个按时间命名的目录。
fn fresh_dir(root: &Path) -> Result<PathBuf> {
    let name = chrono::Local::now().format("%m%d-%H%M%S").to_string();
    for n in 1..100 {
        let d = root.join(if n == 1 { name.clone() } else { format!("{name}-{n}") });
        match std::fs::create_dir_all(root).and_then(|_| std::fs::create_dir(&d)) {
            Ok(()) => return Ok(d),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(format!("收件文件夹写不进去：{e}")),
        }
    }
    Err("收件文件夹写不进去".into())
}

fn add(b: Batch) -> Result<()> {
    let _g = hold(&INBOX);
    let mut all = load();
    all.insert(0, b);
    save(&all)
}

/// 只删清单里记着的文件；目录里有别的东西就留着目录。
fn erase(b: &Batch) -> bool {
    for p in b.paths() {
        if std::fs::remove_file(&p).is_err() {
            return false;
        }
    }
    let _ = std::fs::remove_dir(&b.dir);
    true
}

/// 到期的删掉，正被占用的下次再删。返回有没有删。
fn sweep() -> bool {
    let hours = config::get().inbox_hours as i64;
    let _g = hold(&INBOX);
    if let Ok(r) = root() {
        // 断了一天还没接着送的半截。
        for d in std::fs::read_dir(r).into_iter().flatten().flatten() {
            let old = d.metadata().and_then(|m| m.modified()).is_ok_and(|t| t.elapsed().is_ok_and(|e| e.as_secs() > 86_400));
            if old && d.file_name().to_string_lossy().strip_prefix(".part-").is_some_and(is_id) {
                let _ = std::fs::remove_dir_all(d.path());
            }
        }
    }
    if hours == 0 {
        return false;
    }
    let all = load();
    let keep: Vec<Batch> = all.iter().filter(|b| now_ms() - b.at < hours * 3_600_000 || !erase(b)).cloned().collect();
    let gone = keep.len() != all.len();
    if gone {
        let _ = save(&keep);
    }
    gone
}

pub fn start(app: AppHandle) {
    let _ = std::thread::Builder::new().name("inbox".into()).spawn(move || loop {
        if sweep() {
            let _ = app.emit("phone-changed", ());
        }
        std::thread::sleep(Duration::from_secs(600));
    });
}

fn is_id(s: &str) -> bool {
    s.len() == 32 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

#[derive(Deserialize)]
struct Offer {
    id: String,
    #[serde(default)]
    fresh: bool,
    files: Vec<Item>,
}

/// 收一批到 [root]。整批收齐才露面；同一批送第二遍（上次的回话丢了）不会多出一份。
fn take(root: &Path, known: impl Fn(&str) -> bool, io: &mut (impl Read + Write)) -> Result<Option<(Batch, bool)>> {
    let o: Offer = lan::receive(io, 1 << 20)?;
    if !is_id(&o.id) || o.files.is_empty() || o.files.len() > MOST || o.files.iter().any(|f| f.bytes == 0 || f.bytes > FILE_MAX) {
        return Err("手机送来的清单不对".into());
    }
    if known(&o.id) {
        lan::send(io, &json!({ "need": [] }))?;
        lan::send(io, &json!({ "ok": true }))?;
        return Ok(None);
    }
    let part = root.join(format!(".part-{}", o.id));
    std::fs::create_dir_all(&part).map_err(|e| format!("收件文件夹写不进去：{e}"))?;
    let need: Vec<usize> = (0..o.files.len()).filter(|i| std::fs::metadata(part.join(i.to_string())).map(|m| m.len()).ok() != Some(o.files[*i].bytes)).collect();
    lan::send(io, &json!({ "need": need }))?;
    for i in need {
        let tmp = part.join(format!("{i}.tmp"));
        let mut f = BufWriter::with_capacity(256 << 10, std::fs::File::create(&tmp).map_err(err)?);
        let n = std::io::copy(&mut io.take(o.files[i].bytes), &mut f).map_err(err)?;
        f.flush().map_err(err)?;
        drop(f);
        if n != o.files[i].bytes {
            return Err("文件没传完".into());
        }
        std::fs::rename(&tmp, part.join(i.to_string())).map_err(err)?;
    }
    let dir = fresh_dir(root)?;
    let mut used = HashSet::new();
    let mut files = Vec::new();
    for (i, f) in o.files.iter().enumerate() {
        let name = distinct(clean(&f.name), &mut used);
        std::fs::rename(part.join(i.to_string()), dir.join(&name)).map_err(err)?;
        files.push(Item { name, bytes: f.bytes });
    }
    let _ = std::fs::remove_dir_all(&part);
    Ok(Some((Batch { id: o.id, at: now_ms(), dir, files }, o.fresh)))
}

pub fn serve_send(app: &AppHandle, io: &mut (impl Read + Write)) -> Result<()> {
    // 两趟同时来的话排队收，免得同一批收两份。
    static ONE: Mutex<()> = Mutex::new(());
    let _one = hold(&ONE);
    let Some((b, fresh)) = take(&root()?, |id| load().iter().any(|b| b.id == id), io)? else { return Ok(()) };
    add(b.clone())?;
    lan::send(io, &json!({ "ok": true }))?;
    let _ = app.emit("phone-changed", ());
    let n = b.files.len();
    let what = if b.files.iter().all(|f| is_image(&f.name)) { "张图" } else { "个文件" };
    // 刚选的直接能粘贴；回家才补发来的不动正在用的剪贴板。
    if fresh && clipboard::put_files(&b.paths()).is_ok() {
        crate::tell(app, format!("收到手机 {n} {what}，直接粘贴就行"));
    } else {
        crate::tell(app, format!("收到手机 {n} {what}，在「历史 → 手机」里"));
    }
    Ok(())
}

fn is_image(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    [".png", ".jpg", ".jpeg", ".webp", ".gif", ".bmp"].iter().any(|e| n.ends_with(e))
}

// ------------------------------------------------------------------ 常驻连接

type Answer = Result<(Value, Vec<u8>)>;
struct Job {
    ask: Value,
    files: Vec<PathBuf>,
    back: SyncSender<Answer>,
}
static LINK: Mutex<Option<SyncSender<Job>>> = Mutex::new(None);

/// 解除配对、换手机时断开。
pub fn cut() {
    *hold(&LINK) = None;
}

pub fn serve_link(app: &AppHandle, io: &mut (impl Read + Write)) -> Result<()> {
    let (tx, rx) = sync_channel::<Job>(256);
    // 换上新的，旧的那条收不到活就自己结束。
    *hold(&LINK) = Some(tx);
    let _ = app.emit("phone-link", true);
    let out = work(io, &rx);
    // 收尾：后面排着的活不会再有人做，丢掉后问的人会立刻知道断了。
    if let Err(e) = &out {
        let mut l = hold(&LINK);
        drop(rx);
        // 通道另一头已经没了的才是自己这条，别误删刚换上的。
        if l.as_ref().is_some_and(|t| matches!(t.try_send(Job { ask: Value::Null, files: vec![], back: sync_channel(1).0 }), Err(std::sync::mpsc::TrySendError::Disconnected(_)))) {
            *l = None;
            drop(l);
            let _ = app.emit("phone-link", false);
        }
        return Err(e.clone());
    }
    let _ = app.emit("phone-link", hold(&LINK).is_some());
    Ok(())
}

fn work(io: &mut (impl Read + Write), rx: &Receiver<Job>) -> Result<()> {
    loop {
        match rx.recv_timeout(BEAT) {
            Ok(job) => {
                let got = one(io, &job);
                let broken = got.as_ref().err().cloned();
                let _ = job.back.try_send(got);
                if let Some(e) = broken {
                    return Err(e);
                }
            }
            Err(RecvTimeoutError::Timeout) => {
                lan::send(io, &json!({ "do": "beat" }))?;
                lan::receive::<Value>(io, 1024)?;
            }
            Err(RecvTimeoutError::Disconnected) => return Ok(()),
        }
    }
}

/// 问一句、答一句；出错就是连接坏了（手机自己说的办不到放在回话的 error 里）。
fn one(io: &mut (impl Read + Write), job: &Job) -> Answer {
    lan::send(io, &job.ask)?;
    if let Some(list) = job.ask["files"].as_array() {
        for (p, f) in job.files.iter().zip(list) {
            let want = f["bytes"].as_u64().unwrap_or(0);
            let mut file = std::fs::File::open(p).map_err(err)?.take(want);
            if std::io::copy(&mut file, io).map_err(err)? != want {
                return Err("文件在发送途中变了".into());
            }
        }
        io.flush().map_err(err)?;
    }
    let head: Value = lan::receive(io, 1 << 20)?;
    let n = head["bytes"].as_u64().unwrap_or(0);
    if n > PHOTO_MAX {
        return Err("照片太大".into());
    }
    let mut body = Vec::new();
    if io.take(n).read_to_end(&mut body).map_err(err)? as u64 != n {
        return Err("照片没传完".into());
    }
    Ok((head, body))
}

const AWAY: &str = "手机没连上，点亮手机屏幕再试";

async fn ask(ask: Value, files: Vec<PathBuf>) -> Answer {
    tauri::async_runtime::spawn_blocking(move || {
        let (back, wait) = sync_channel(1);
        let tx = hold(&LINK).clone().ok_or(AWAY)?;
        tx.try_send(Job { ask, files, back }).map_err(|_| AWAY)?;
        drop(tx);
        let (head, body) = wait.recv().map_err(|_| AWAY)??;
        match head["error"].as_str() {
            Some("off") => Err("off".into()),
            Some(e) => Err(e.into()),
            None => Ok((head, body)),
        }
    })
    .await
    .map_err(err)?
}

/// 电脑这边刚复制了东西，叫手机来取，不用等键盘弹出来。
pub fn nudge() {
    if let Some(tx) = hold(&LINK).as_ref() {
        let _ = tx.try_send(Job { ask: json!({ "do": "clip" }), files: vec![], back: sync_channel(1).0 });
    }
}

// ------------------------------------------------------------------ 通知

#[derive(Deserialize)]
struct Note {
    #[serde(default)]
    app: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    text: String,
}
#[derive(Deserialize)]
struct Notes {
    notes: Vec<Note>,
}

pub fn serve_note(io: &mut (impl Read + Write)) -> Result<()> {
    let all: Notes = lan::receive(io, 256 << 10)?;
    lan::send(io, &json!({ "ok": true }))?;
    if config::get().phone_notes {
        for n in all.notes.iter().take(10) {
            notify(n).map_err(|e| format!("通知弹不出来：{e}"))?;
        }
    }
    Ok(())
}

fn notify(n: &Note) -> windows::core::Result<()> {
    use windows::core::{w, HSTRING};
    use windows::Data::Xml::Dom::XmlDocument;
    use windows::Win32::System::Registry::{RegSetKeyValueW, HKEY_CURRENT_USER, REG_SZ};
    use windows::UI::Notifications::{ToastNotification, ToastNotificationManager};
    static NAMED: std::sync::Once = std::sync::Once::new();
    // 不是商店应用，要先登记一个名字 Windows 才肯显示。
    NAMED.call_once(|| unsafe {
        let name: Vec<u16> = "山谷 · 手机\0".encode_utf16().collect();
        let _ = RegSetKeyValueW(HKEY_CURRENT_USER, w!("Software\\Classes\\AppUserModelId\\local.valley.phone"), w!("DisplayName"), REG_SZ.0, Some(name.as_ptr() as *const _), (name.len() * 2) as u32);
    });
    let doc = XmlDocument::new()?;
    doc.LoadXml(&HSTRING::from(toast_xml(n)))?;
    ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from("local.valley.phone"))?.Show(&ToastNotification::CreateToastNotification(&doc)?)
}

fn toast_xml(n: &Note) -> String {
    let esc = |s: &str| {
        s.chars().filter(|c| !c.is_control() || *c == '\n').collect::<String>().replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
    };
    format!(
        "<toast><visual><binding template=\"ToastGeneric\"><text>{}</text><text>{}</text><text placement=\"attribution\">{}</text></binding></visual><audio silent=\"true\"/></toast>",
        esc(if n.title.is_empty() { &n.app } else { &n.title }), esc(&n.text), esc(&n.app)
    )
}

// ------------------------------------------------------------------ 界面

#[derive(Serialize)]
pub struct Shown {
    id: String,
    at: i64,
    /// 什么时候自动删，0 是不删。
    until: i64,
    dir: String,
    files: Vec<ShownFile>,
}
#[derive(Serialize)]
struct ShownFile {
    name: String,
    bytes: u64,
    image: bool,
}

#[tauri::command]
pub async fn phone_linked() -> bool {
    hold(&LINK).is_some()
}

#[tauri::command]
pub async fn phone_batches() -> Vec<Shown> {
    let hours = config::get().inbox_hours as i64;
    let _g = hold(&INBOX);
    load()
        .into_iter()
        .map(|b| Shown {
            until: if hours == 0 { 0 } else { b.at + hours * 3_600_000 },
            files: b.files.iter().filter(|f| b.dir.join(&f.name).exists()).map(|f| ShownFile { image: is_image(&f.name), name: f.name.clone(), bytes: f.bytes }).collect(),
            id: b.id,
            at: b.at,
            dir: b.dir.to_string_lossy().into_owned(),
        })
        .collect()
}

fn batch(id: &str) -> Result<Batch> {
    let _g = hold(&INBOX);
    load().into_iter().find(|b| b.id == id).ok_or_else(|| "这批已经删了".into())
}

#[tauri::command]
pub async fn phone_file(id: String, name: String) -> Result<tauri::ipc::Response> {
    let b = batch(&id)?;
    let f = b.files.iter().find(|f| f.name == name && f.bytes < 32 << 20).ok_or("没有这个文件")?;
    Ok(tauri::ipc::Response::new(std::fs::read(b.dir.join(&f.name)).map_err(|_| "文件不在了")?))
}

/// 整批放进剪贴板：[paths] 为真时放的是一行一个的文件路径。
#[tauri::command]
pub async fn phone_copy(id: String, paths: bool) -> Result<()> {
    let list = batch(&id)?.paths();
    if list.is_empty() {
        return Err("文件不在了".into());
    }
    if paths {
        let text = list.iter().map(|p| p.to_string_lossy()).collect::<Vec<_>>().join("\r\n");
        return if crate::copy_to_clipboard(&text) { Ok(()) } else { Err("剪贴板写不进去".into()) };
    }
    clipboard::put_files(&list)
}

#[tauri::command]
pub async fn phone_open(id: String) -> Result<()> {
    use windows::core::{w, HSTRING};
    use windows::Win32::UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL};
    let dir = batch(&id)?.dir;
    let r = unsafe { ShellExecuteW(None, w!("explore"), &HSTRING::from(dir.as_os_str()), None, None, SW_SHOWNORMAL) };
    if r.0 as usize > 32 { Ok(()) } else { Err("文件夹打不开".into()) }
}

#[tauri::command]
pub async fn phone_delete(app: AppHandle, id: String) -> Result<()> {
    {
        let _g = hold(&INBOX);
        let mut all = load();
        if let Some(i) = all.iter().position(|b| b.id == id) {
            if !erase(&all[i]) {
                return Err("有文件正在被别的程序用，关掉再删".into());
            }
            all.remove(i);
            save(&all)?;
        }
    }
    let _ = app.emit("phone-changed", ());
    Ok(())
}

/// 选文件夹，或者选几个文件。取消返回空。
fn dialog(app: &AppHandle, folder: bool) -> Result<Vec<PathBuf>> {
    use windows::Win32::System::Com::*;
    use windows::Win32::UI::Shell::{FileOpenDialog, IFileOpenDialog, FOS_ALLOWMULTISELECT, FOS_FORCEFILESYSTEM, FOS_PICKFOLDERS, SIGDN_FILESYSPATH};
    use windows::core::w;
    // 只挂在山谷自己的窗口上。挂到“当前最前面的窗口”会盖住别的软件，还顶着人家的图标。
    let owner = app.get_webview_window("main").and_then(|w| w.hwnd().ok()).map(|h| h.0 as isize).unwrap_or(0);
    std::thread::spawn(move || unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let out = (|| -> windows::core::Result<Vec<PathBuf>> {
            let d: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
            d.SetOptions(d.GetOptions()? | FOS_FORCEFILESYSTEM | if folder { FOS_PICKFOLDERS } else { FOS_ALLOWMULTISELECT })?;
            let (title, ok) = if folder { (w!("选一个文件夹，存到里面"), w!("存到这里")) } else { (w!("选要发到手机的文件"), w!("发到手机")) };
            d.SetTitle(title)?;
            d.SetOkButtonLabel(ok)?;
            if d.Show(Some(windows::Win32::Foundation::HWND(owner as *mut _))).is_err() {
                return Ok(vec![]);
            }
            let all = d.GetResults()?;
            let mut list = Vec::new();
            for i in 0..all.GetCount()? {
                let name = all.GetItemAt(i)?.GetDisplayName(SIGDN_FILESYSPATH)?;
                list.extend(name.to_string().ok().map(PathBuf::from));
                CoTaskMemFree(Some(name.0 as *const _));
            }
            Ok(list)
        })();
        CoUninitialize();
        out.map_err(|e| format!("打不开选文件窗口：{e}"))
    })
    .join()
    .unwrap_or_else(|_| Err("打不开选文件窗口".into()))
}

#[tauri::command]
pub async fn pick_folder(app: AppHandle) -> Result<Option<String>> {
    let got = tauri::async_runtime::spawn_blocking(move || dialog(&app, true)).await.map_err(err)??;
    Ok(got.into_iter().next().map(|p| p.to_string_lossy().into_owned()))
}

/// 发文件到手机。没给 [paths] 就弹窗选。返回发了几个。
#[tauri::command]
pub async fn phone_send(app: AppHandle, paths: Option<Vec<PathBuf>>) -> Result<usize> {
    let list = match paths {
        Some(p) => p,
        None => tauri::async_runtime::spawn_blocking(move || dialog(&app, false)).await.map_err(err)??,
    };
    if list.is_empty() {
        return Ok(0);
    }
    if list.len() > MOST {
        return Err(format!("一次最多 {MOST} 个"));
    }
    let mut files = Vec::new();
    for p in &list {
        let m = std::fs::metadata(p).map_err(|_| "有文件读不了")?;
        if m.is_dir() {
            return Err("文件夹发不了，先压缩成一个文件".into());
        }
        if m.len() == 0 || m.len() > FILE_MAX {
            return Err("有空文件，或者超过 4 GB 的文件".into());
        }
        // 先打开试一下，别发到一半才发现被占用。
        std::fs::File::open(p).map_err(|_| "有文件正在被别的程序用")?;
        files.push(json!({ "name": p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(), "bytes": m.len() }));
    }
    let n = list.len();
    ask(json!({ "do": "take", "files": files }), list).await?;
    Ok(n)
}

#[tauri::command]
pub async fn photo_list(shots: bool, offset: u32, limit: u32) -> Result<Value> {
    Ok(ask(json!({ "do": "list", "shots": shots, "offset": offset, "limit": limit }), vec![]).await?.0["items"].take())
}

#[tauri::command]
pub async fn photo_thumb(id: i64) -> Result<tauri::ipc::Response> {
    Ok(tauri::ipc::Response::new(ask(json!({ "do": "thumb", "id": id }), vec![]).await?.1))
}

/// 取原图存进 [dir]，返回真正存下的文件。HEIC 在手机上就转成了 JPEG。
async fn fetch(ids: &[i64], dir: &Path) -> Result<Vec<Item>> {
    let mut used: HashSet<String> = std::fs::read_dir(dir).map_err(|e| format!("文件夹打不开：{e}"))?.flatten().map(|f| f.file_name().to_string_lossy().to_lowercase()).collect();
    let mut out = Vec::new();
    for id in ids {
        let (head, body) = ask(json!({ "do": "full", "id": id }), vec![]).await?;
        let name = distinct(clean(head["name"].as_str().unwrap_or("photo.jpg")), &mut used);
        std::fs::write(dir.join(&name), &body).map_err(|e| format!("存不下来：{e}"))?;
        out.push(Item { name, bytes: body.len() as u64 });
    }
    Ok(out)
}

/// 复制手机照片：当成收到的一批，同样到期自动删。
#[tauri::command]
pub async fn photo_copy(app: AppHandle, ids: Vec<i64>) -> Result<()> {
    if ids.is_empty() || ids.len() > MOST {
        return Err(format!("一次选 1 到 {MOST} 张"));
    }
    let dir = fresh_dir(&root()?)?;
    let files = match fetch(&ids, &dir).await {
        Ok(f) => f,
        Err(e) => {
            // 目录是刚建的，里面只有这次取到一半的。
            let _ = std::fs::remove_dir_all(&dir);
            return Err(e);
        }
    };
    let b = Batch { id: config::new_id(), at: now_ms(), dir, files };
    let paths = b.paths();
    add(b)?;
    let _ = app.emit("phone-changed", ());
    clipboard::put_files(&paths)
}

#[tauri::command]
pub async fn photo_save(ids: Vec<i64>, dir: PathBuf) -> Result<usize> {
    Ok(fetch(&ids, &dir).await?.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Pipe(std::io::Cursor<Vec<u8>>, Vec<u8>);
    impl Read for Pipe {
        fn read(&mut self, b: &mut [u8]) -> std::io::Result<usize> {
            self.0.read(b)
        }
    }
    impl Write for Pipe {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            self.1.extend_from_slice(b);
            Ok(b.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    fn pipe(offer: Value, body: &[u8]) -> Pipe {
        let mut b = Vec::new();
        lan::send(&mut b, &offer).unwrap();
        b.extend_from_slice(body);
        Pipe(std::io::Cursor::new(b), vec![])
    }

    #[test]
    fn a_broken_batch_resumes_and_never_lands_twice() {
        let tmp = tempfile::tempdir().unwrap();
        let id = "0123456789abcdef0123456789abcdef";
        let offer = json!({ "id": id, "fresh": true, "files": [{ "name": "a.png", "bytes": 3 }, { "name": "A.png", "bytes": 4 }] });
        // 第二个送到一半断了：什么都不该露面。
        assert!(take(tmp.path(), |_| false, &mut pipe(offer.clone(), b"xyz12")).is_err());
        let seen: Vec<_> = std::fs::read_dir(tmp.path()).unwrap().flatten().map(|d| d.file_name().into_string().unwrap()).collect();
        assert_eq!(seen, [format!(".part-{id}")]);
        // 再来一趟只要缺的那个。
        let mut p = pipe(offer.clone(), b"1234");
        let (b, fresh) = take(tmp.path(), |_| false, &mut p).unwrap().unwrap();
        assert_eq!(lan::receive::<Value>(&mut &p.1[..], 1024).unwrap(), json!({ "need": [1] }));
        assert!(fresh);
        assert_eq!(b.files.iter().map(|f| f.name.as_str()).collect::<Vec<_>>(), ["a.png", "A-2.png"]);
        assert_eq!(std::fs::read(b.dir.join("A-2.png")).unwrap(), b"1234");
        // 回话丢了又送一遍：说都有了，不再收。
        assert!(take(tmp.path(), |k| k == id, &mut pipe(offer, b"")).unwrap().is_none());
        // 删的时候不碰别人放进去的文件。
        std::fs::write(b.dir.join("别人的.txt"), "x").unwrap();
        assert!(erase(&b));
        assert!(b.dir.join("别人的.txt").exists() && !b.dir.join("a.png").exists());
    }

    #[test]
    fn names_and_offers_from_the_phone_are_not_trusted() {
        assert_eq!(clean(r"..\..\evil.exe"), ".._.._evil.exe");
        assert_eq!(clean("a/b:c?.png"), "a_b_c_.png");
        assert_eq!(clean("con.txt"), "_con.txt");
        assert_eq!(clean("  .. "), "file");
        let tmp = tempfile::tempdir().unwrap();
        for bad in [json!({ "id": "../x", "files": [{ "name": "a", "bytes": 1 }] }), json!({ "id": "0123456789abcdef0123456789abcdef", "files": [] })] {
            assert!(take(tmp.path(), |_| false, &mut pipe(bad, b"1")).is_err());
        }
        let xml = toast_xml(&Note { app: "微信".into(), title: "<b>&\u{1}".into(), text: "\"hi\"".into() });
        assert!(xml.contains("&lt;b&gt;&amp;</text>") && xml.contains("&quot;hi&quot;"));
    }
}
