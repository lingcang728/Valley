//! 录音纪要：录（或导入）一段长声音，边转写边让 DeepSeek 写成图文纪要，最后补一张总结。
//! 每条放在 `minutes/<id>/`：`meta.json`（列表用）、`doc.json`（转写和纪要）、`audio.wav` → `audio.m4a`。
//! 识别在本机；只有转写文字会发给 DeepSeek，没填 Key 或在「忠实听写」模式下就只转写。
mod capture;
mod cut;
mod media;
mod note;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{mpsc, Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager};

use capture::{Control, Source};
use cut::{Cutter, Segment, Sentence, RATE};
use valley_text::polish;
use valley_text::speech::Decoded;

type Result<T> = std::result::Result<T, String>;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum State {
    Recording,
    /// 录完了（或导入的），还在转写、写纪要。
    Working,
    #[default]
    Done,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct Meta {
    id: String,
    title: String,
    /// 标题是用户自己改的，总结不再盖掉。
    named: bool,
    created: i64,
    ms: i64,
    state: State,
    source: String,
    /// 出了什么问题，给用户看。
    note: String,
    brief: String,
    /// 写这份纪要的花费，元。
    cost: f64,
    /// 最近一次变化，手机按它判断要不要重新取。
    updated: i64,
    /// 声音从哪个文件读来；还没读完就退出的话，下次接着读。
    file: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct Doc {
    sentences: Vec<Sentence>,
    blocks: Vec<note::Block>,
    summary: Option<note::Summary>,
    /// 写到第几句了。
    noted: u32,
    /// 转写到第几个样本了，中断后从这里接着来。
    heard: usize,
    /// 有几段识别出错、没有转写。
    missed: u32,
}

struct Live {
    meta: Meta,
    doc: Doc,
    ctl: Arc<Control>,
}
type Shared = Arc<Mutex<Live>>;

/// 正在录或正在处理的。别的都在磁盘上。
static ACTIVE: Mutex<Option<HashMap<String, Shared>>> = Mutex::new(None);
static ROOT: OnceLock<PathBuf> = OnceLock::new();
/// 通知页面刷新用；单测里没有。
static APP: OnceLock<AppHandle> = OnceLock::new();
static PERCENT: AtomicU32 = AtomicU32::new(0);

fn active<R>(f: impl FnOnce(&mut HashMap<String, Shared>) -> R) -> R {
    f(ACTIVE.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(HashMap::new))
}
fn hold(s: &Shared) -> std::sync::MutexGuard<'_, Live> {
    s.lock().unwrap_or_else(|e| e.into_inner())
}

fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64)
}

/// 编号只会是数字，别的一律不认，免得拼出别处的路径。
fn dir(id: &str) -> Result<PathBuf> {
    if id.is_empty() || id.len() > 20 || !id.bytes().all(|b| b.is_ascii_digit()) {
        return Err("没有这份纪要".into());
    }
    Ok(ROOT.get().ok_or("还没准备好")?.join(id))
}

fn write(path: &Path, v: &impl Serialize) -> Result<()> {
    let tmp = path.with_extension("tmp");
    let bytes = serde_json::to_vec(v).map_err(|e| e.to_string())?;
    std::fs::write(&tmp, bytes).and_then(|_| std::fs::rename(&tmp, path)).map_err(|e| format!("纪要存不下来：{e}"))
}
fn read<T: serde::de::DeserializeOwned>(path: &Path) -> Option<T> {
    serde_json::from_slice(&std::fs::read(path).ok()?).ok()
}

fn changed(id: &str) {
    if let Some(app) = APP.get() {
        let _ = app.emit_to("main", "minutes-changed", id);
    }
}

fn save(s: &Shared) {
    let mut live = hold(s);
    live.meta.updated = now_ms();
    if let Ok(d) = dir(&live.meta.id) {
        if let Err(e) = write(&d.join("doc.json"), &live.doc).and_then(|_| write(&d.join("meta.json"), &live.meta)) {
            eprintln!("{e}");
        }
    }
    changed(&live.meta.id);
}

// ------------------------------------------------------------------ 转写

fn hear(s: &Shared, seg: Segment) {
    let end = seg.at + seg.pcm.len();
    let (a, b) = (cut::ms(seg.at), cut::ms(end));
    let mut text = String::new();
    let mut failed = false;
    if !seg.silent {
        // 说话键的听写排在同一个队里，一段最长 28 秒，本机不到一秒就识别完，不会让听写久等。
        for live in [true, false] {
            let request = [u64::MAX, seg.at as u64];
            failed = false;
            let pending = crate::shared_decoder().submit(seg.pcm.clone(), RATE as u32, crate::ASR_STYLE, request, live);
            match pending.rx.recv_timeout(Duration::from_secs(120)) {
                Ok(Ok(Decoded::Piece(p))) => text = p.text,
                Ok(Ok(Decoded::Empty)) => {}
                Ok(Ok(Decoded::Deferred)) => continue,
                Ok(Err(e)) => {
                    eprintln!("纪要有一段没识别出来：{e}");
                    failed = true;
                    continue;
                }
                Err(_) => {
                    failed = true;
                    continue;
                }
            }
            break;
        }
    }
    let text = crate::text::normalize(&crate::dict::with(|d| d.apply(&text).0));
    {
        let mut live = hold(s);
        let next = live.doc.sentences.last().map_or(1, |x| x.id + 1);
        live.doc.sentences.extend(cut::sentences(&text, a, b, next));
        live.doc.heard = end;
        live.doc.missed += failed as u32;
        live.meta.ms = live.meta.ms.max(b);
    }
    save(s);
}

/// 一边收切好的段一边转写；写纪要在另一条线上，网络慢不耽误转写。
fn follow(s: &Shared, rx: mpsc::Receiver<Segment>, total: usize) {
    let (tick, ticks) = mpsc::channel::<()>();
    let writer = {
        let s = s.clone();
        std::thread::spawn(move || {
            let mut wait = Instant::now();
            while ticks.recv().is_ok() {
                while ticks.try_recv().is_ok() {}
                if Instant::now() >= wait && write_some(&s, false).is_err() {
                    // 断网或者出错：过一会儿再写，话都留着。
                    wait = Instant::now() + Duration::from_secs(60);
                }
            }
        })
    };
    for seg in rx {
        let at = seg.at;
        hear(s, seg);
        if total > 0 {
            PERCENT.store((at as u64 * 100 / total as u64) as u32, Ordering::Relaxed);
        }
        let _ = tick.send(());
    }
    drop(tick);
    let _ = writer.join();
}

// ------------------------------------------------------------------ 写纪要

fn can_write() -> bool {
    let cfg = crate::config::get();
    cfg.mode == crate::Mode::Deep && cfg.api_ready()
}

const RULES: &str = include_str!("../../prompts/minutes/visual-note-rules.md");
const FORMAT: &str = include_str!("../../prompts/minutes/note-format.md");
const LIVE: &str = include_str!("../../prompts/minutes/live-notes.md");
const SUMMARY: &str = include_str!("../../prompts/minutes/summary.md");
const REVIEW: &str = include_str!("../../prompts/minutes/review-notes.md");
const REVIEW_SUMMARY: &str = include_str!("../../prompts/minutes/review-summary.md");
/// 来自听写历史的回顾，不是录音。它的句子时间是真实时刻。
const FROM_HISTORY: &str = "review";

fn lines(list: &[Sentence], review: bool) -> String {
    let at = |ms: i64| chrono::DateTime::from_timestamp_millis(ms).map(|t| t.with_timezone(&chrono::Local).format(" %m-%d %H:%M").to_string()).unwrap_or_default();
    list.iter().map(|s| format!("#{}{} {}\n", s.id, if review { at(s.a) } else { String::new() }, s.text)).collect()
}

fn terms(text: &str) -> String {
    crate::dict::with(|d| d.candidates_for(text, 60)).join("、")
}

fn charge(s: &Shared, r: &polish::TranslateResult) {
    if let Some(yuan) = r.usage.as_ref().and_then(|u| u.cost_yuan) {
        hold(s).meta.cost += yuan;
    }
}

/// 还没写进纪要的话够一块了就写一块。[all] 是录完了，剩多少都写。
fn write_some(s: &Shared, all: bool) -> Result<bool> {
    if !can_write() {
        return Ok(false);
    }
    let (part, heard, written, review) = {
        let live = hold(s);
        let review = live.meta.source == FROM_HISTORY;
        let doc = &live.doc;
        let at = doc.sentences.partition_point(|x| x.id <= doc.noted);
        let fresh = &doc.sentences[at..];
        let Some(first) = fresh.first() else { return Ok(false) };
        let size = |n: usize| fresh[..n].iter().map(|x| x.text.chars().count()).sum::<usize>();
        let span = |n: usize| fresh[n - 1].b - first.a;
        let whole = fresh.len();
        let long = span(whole) >= 120_000 && size(whole) >= 300 || span(whole) >= 300_000 && size(whole) >= 60;
        if !all && !long {
            return Ok(false);
        }
        let mut n = (1..=whole).take_while(|&n| n == 1 || if review { size(n) <= 6000 } else { span(n) <= 200_000 && size(n) <= 2200 }).last().unwrap_or(1);
        // 剩一点点尾巴就并进来，别单独写一块。
        if all && size(whole) - size(n) < 200 {
            n = whole;
        }
        if all && n == whole && size(whole) < 12 {
            return Ok(false);
        }
        let titles: Vec<String> = doc.blocks.iter().rev().take(8).rev().map(|b| format!("- {}（{}）", b.title, b.topic)).collect();
        let person = doc.blocks.iter().rev().take(4).any(|b| b.ui.contains("<Person"));
        let written = format!(
            "ALREADY WRITTEN:\n{}\n\nPEOPLE: {}",
            if titles.is_empty() { "（还没有，这是第一块，前面先写 @@section）".into() } else { titles.join("\n") },
            if person { "最近几块已经画过人，这一块不要画人。" } else { "只有讲到一个人的感受或人和人的关系时才画人。" }
        );
        (fresh[..n].to_vec(), doc.sentences[at.saturating_sub(12)..at].to_vec(), written, review)
    };
    let new = lines(&part, review);
    let user = format!("TERMS: {}\n\nHEARD BEFORE:\n{}\n{written}\n\nNEW:\n{new}", terms(&new), lines(&heard, review));
    let system = [RULES, FORMAT, if review { REVIEW } else { LIVE }].join("\n\n---\n\n");
    let r = polish::long_reply(&crate::config::get().deep_api(), &system, &user, "纪要", Duration::from_secs(180), serde_json::json!({ "temperature": 0.6, "max_tokens": 8000 }));
    charge(s, &r);
    if !r.ok {
        hold(s).meta.note = format!("纪要没写完：{}", r.message);
        save(s);
        return Err(r.message);
    }
    {
        let mut live = hold(s);
        let shown = [part[0].id, part[part.len() - 1].id];
        note::absorb(&mut live.doc.blocks, &r.text, shown);
        live.doc.noted = shown[1];
        live.meta.note.clear();
    }
    save(s);
    Ok(true)
}

fn summarize(s: &Shared) -> Result<()> {
    if !can_write() {
        return Ok(());
    }
    let (text, last, review) = {
        let live = hold(s);
        let (doc, review) = (&live.doc, live.meta.source == FROM_HISTORY);
        let all = lines(&doc.sentences, review);
        let last = doc.sentences.last().map_or(0, |x| x.id);
        // 三四个小时以上的才会这么长：改看纪要里的要点。
        let text = if all.chars().count() <= 90_000 {
            all
        } else {
            doc.blocks.iter().flat_map(|b| &b.plain).map(|p| format!("#{} {}\n", p.s.map_or(1, |s| s[0]), p.text)).collect()
        };
        (text, last, review)
    };
    if text.chars().count() < 30 {
        return Ok(());
    }
    let user = format!("TERMS: {}\n\n{text}", terms(&text));
    let system = if review { format!("{REVIEW_SUMMARY}\n\n---\n\n{SUMMARY}") } else { SUMMARY.into() };
    let extra = serde_json::json!({ "temperature": 0.3, "max_tokens": 4000, "response_format": { "type": "json_object" } });
    let r = polish::long_reply(&crate::config::get().deep_api(), &system, &user, "总结", Duration::from_secs(120), extra);
    charge(s, &r);
    if !r.ok {
        return Err(r.message);
    }
    let got = note::summary(&r.text, last)?;
    let mut live = hold(s);
    if !live.meta.named && !got.title.is_empty() {
        live.meta.title = got.title.clone();
    }
    live.meta.brief = got.brief.clone();
    live.doc.summary = Some(got);
    drop(live);
    save(s);
    Ok(())
}

/// 录完或读完之后：写完剩下的、写总结、压缩录音，收进列表。
fn finish(s: &Shared) {
    let mut trouble = String::new();
    loop {
        match write_some(s, true) {
            Ok(true) => {}
            Ok(false) => break,
            Err(e) => {
                trouble = format!("纪要没写完：{e}");
                break;
            }
        }
    }
    if trouble.is_empty() {
        if let Err(e) = summarize(s) {
            trouble = format!("总结没写出来：{e}");
        }
    }
    let id = {
        let mut live = hold(s);
        if live.doc.missed > 0 {
            trouble = format!("有 {} 段没识别出来，可以重新转写。{trouble}", live.doc.missed);
        } else if live.doc.sentences.is_empty() && trouble.is_empty() {
            trouble = "这段录音里没有听到说话".into();
        }
        live.meta.note = trouble;
        live.meta.id.clone()
    };
    if let Ok(wav) = dir(&id).map(|d| d.join("audio.wav")) {
        if wav.exists() {
            if let Err(e) = media::shrink(&wav) {
                eprintln!("纪要录音没压缩：{e}");
            }
        }
    }
    hold(s).meta.state = State::Done;
    save(s);
    active(|a| a.remove(&id));
    changed(&id);
}

// ------------------------------------------------------------------ 几种来源

fn fresh(at: i64, title: String, source: &str, state: State) -> Result<(String, Shared)> {
    let mut at = at;
    while dir(&at.to_string())?.exists() {
        at += 1;
    }
    let id = at.to_string();
    std::fs::create_dir_all(dir(&id)?).map_err(|e| format!("纪要存不下来：{e}"))?;
    let meta = Meta { id: id.clone(), named: !title.is_empty(), title, created: at, state, source: source.into(), ..Default::default() };
    let s: Shared = Arc::new(Mutex::new(Live { meta, doc: Doc::default(), ctl: Arc::default() }));
    active(|a| a.insert(id.clone(), s.clone()));
    save(&s);
    Ok((id, s))
}

fn drop_new(id: &str) {
    active(|a| a.remove(id));
    if let Ok(d) = dir(id) {
        let _ = std::fs::remove_dir_all(d);
    }
}

fn record(source: Source) -> Result<String> {
    if active(|a| a.values().any(|s| hold(s).meta.state == State::Recording)) {
        return Err("已经在录了".into());
    }
    let (id, s) = fresh(now_ms(), String::new(), "record", State::Recording)?;
    let mut wav = media::WavWriter::create(&dir(&id)?.join("audio.wav")).inspect_err(|_| drop_new(&id))?;
    let ctl = hold(&s).ctl.clone();
    let (ready, opened) = mpsc::channel::<Result<()>>();
    let s2 = s.clone();
    std::thread::spawn(move || {
        let s = s2;
        let (tx, rx) = mpsc::channel();
        let asr = {
            let s = s.clone();
            std::thread::spawn(move || follow(&s, rx, 0))
        };
        let mut cutter = Cutter::default();
        let mut flushed = Instant::now();
        let mut started = false;
        let r = capture::run(source, &crate::config::get().mic, &ctl, || { started = true; let _ = ready.send(Ok(())); }, |pcm| {
            wav.push(pcm)?;
            if flushed.elapsed() > Duration::from_secs(5) {
                flushed = Instant::now();
                wav.flush()?;
            }
            hold(&s).meta.ms = cut::ms(wav.samples);
            cutter.push(pcm);
            while let Some(seg) = cutter.next() {
                let _ = tx.send(seg);
            }
            Ok(())
        });
        if !started {
            let _ = ready.send(r);
            drop(tx);
            let _ = asr.join();
            return;
        }
        if let Err(e) = &r {
            hold(&s).meta.note = format!("录音中断：{e}");
        }
        if let Some(seg) = cutter.rest() {
            let _ = tx.send(seg);
        }
        drop(tx);
        let _ = wav.finish();
        hold(&s).meta.state = State::Working;
        tray(false);
        save(&s);
        let _ = asr.join();
        finish(&s);
    });
    match opened.recv().unwrap_or_else(|_| Err("录音没能开始".into())) {
        Ok(()) => {
            tray(true);
            Ok(id)
        }
        Err(e) => {
            drop_new(&id);
            changed(&id);
            Err(e)
        }
    }
}

/// 转写已经在磁盘上的录音，从上次停下的地方接着来。一次只处理一份，排着队。
fn work_through(s: &Shared) {
    static ONE: Mutex<()> = Mutex::new(());
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    PERCENT.store(0, Ordering::Relaxed);
    let (id, heard) = {
        let live = hold(s);
        (live.meta.id.clone(), live.doc.heard)
    };
    let Ok(wav) = dir(&id).map(|d| d.join("audio.wav")) else { return };
    let total = media::samples(&wav);
    if total > heard {
        let (tx, rx) = mpsc::sync_channel(3);
        // sync_channel 的接收端和 channel 的是同一种，读文件会等着转写跟上。
        let reader = std::thread::spawn(move || -> Result<()> {
            let mut src = media::WavReader::open(&wav)?;
            src.skip(heard)?;
            let mut cutter = Cutter::from(heard);
            loop {
                let pcm = src.read(RATE)?;
                if pcm.is_empty() {
                    break;
                }
                cutter.push(&pcm);
                while let Some(seg) = cutter.next() {
                    if tx.send(seg).is_err() {
                        return Ok(());
                    }
                }
            }
            if let Some(seg) = cutter.rest() {
                let _ = tx.send(seg);
            }
            Ok(())
        });
        follow(s, rx, total);
        if let Ok(Err(e)) = reader.join() {
            eprintln!("纪要录音读不下去：{e}");
        }
    }
    finish(s);
}

/// 准备好 16 kHz 的 `audio.wav`。先写临时文件再改名，写到一半退出不会留下半截录音。
fn ready(s: &Shared) -> Result<()> {
    let (d, file) = {
        let live = hold(s);
        (dir(&live.meta.id)?, PathBuf::from(&live.meta.file))
    };
    let (wav, m4a) = (d.join("audio.wav"), d.join("audio.m4a"));
    if !wav.exists() {
        let part = d.join("audio.part");
        let mut out = media::WavWriter::create(&part)?;
        media::decode(if m4a.exists() { &m4a } else { &file }, |pcm| out.push(pcm))?;
        if out.samples < RATE / 2 {
            return Err("这个文件里没有声音".into());
        }
        out.finish()?;
        std::fs::rename(&part, &wav).map_err(|e| e.to_string())?;
    }
    hold(s).meta.ms = cut::ms(media::samples(&wav));
    // 手机传来的那份已经读进来了，不用再留。
    if file.parent() == Some(d.as_path()) {
        let _ = std::fs::remove_file(&file);
    }
    hold(s).meta.file.clear();
    Ok(())
}

/// 声音备好、转写、写纪要，一条龙。
fn process(s: &Shared) {
    if hold(s).meta.source == FROM_HISTORY {
        return finish(s);
    }
    match ready(s) {
        Ok(()) => work_through(s),
        Err(e) => {
            let id = {
                let mut live = hold(s);
                live.meta.note = e;
                live.meta.state = State::Done;
                live.meta.id.clone()
            };
            if let Ok(d) = dir(&id) {
                let _ = std::fs::remove_file(d.join("audio.part"));
            }
            save(s);
            active(|a| a.remove(&id));
            changed(&id);
        }
    }
}

/// 把一个音视频文件收进来做成纪要。
fn take_file(path: PathBuf, title: String) -> Result<String> {
    let (id, s) = fresh(now_ms(), title, "import", State::Working)?;
    hold(&s).meta.file = path.to_string_lossy().into_owned();
    save(&s);
    std::thread::spawn(move || process(&s));
    Ok(id)
}

/// 上次没弄完就退出的，接着弄完。
pub fn start(app: AppHandle) {
    let _ = APP.set(app);
    let root = crate::config::dir().join("minutes");
    let _ = std::fs::create_dir_all(&root);
    let _ = ROOT.set(root);
    std::thread::spawn(move || {
        for meta in on_disk() {
            if meta.state == State::Done {
                continue;
            }
            let Ok(d) = dir(&meta.id) else { continue };
            let doc: Doc = read(&d.join("doc.json")).unwrap_or_default();
            let id = meta.id.clone();
            let s: Shared = Arc::new(Mutex::new(Live { meta: Meta { state: State::Working, ..meta }, doc, ctl: Arc::default() }));
            active(|a| a.insert(id, s.clone()));
            process(&s);
        }
    });
}

fn on_disk() -> Vec<Meta> {
    let Some(root) = ROOT.get() else { return Vec::new() };
    let mut out: Vec<Meta> = std::fs::read_dir(root)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| read::<Meta>(&e.path().join("meta.json")))
        .collect();
    out.sort_by_key(|m| -m.created);
    out
}

fn tray(on: bool) {
    if let Some(t) = APP.get().and_then(|a| a.tray_by_id("valley")) {
        let _ = t.set_tooltip(Some(if on { "山谷 Valley · 正在录纪要" } else { "山谷 Valley" }));
    }
}

// ------------------------------------------------------------------ 给页面用的

#[derive(Serialize)]
pub struct View {
    #[serde(flatten)]
    meta: Meta,
    paused: bool,
    percent: u32,
}

fn view(s: &Shared) -> View {
    let live = hold(s);
    View { meta: live.meta.clone(), paused: live.ctl.paused.load(Ordering::Relaxed), percent: PERCENT.load(Ordering::Relaxed) }
}

#[tauri::command(async)]
pub fn minutes_list() -> Vec<View> {
    let now = active(|a| a.clone());
    on_disk().into_iter().map(|m| now.get(&m.id).map(view).unwrap_or(View { meta: m, paused: false, percent: 0 })).collect()
}

#[derive(Serialize)]
pub struct Full {
    #[serde(flatten)]
    view: View,
    #[serde(flatten)]
    doc: Doc,
    audio: bool,
    can_write: bool,
}

#[tauri::command(async)]
pub fn minutes_get(id: String) -> Result<Full> {
    let d = dir(&id)?;
    let audio = d.join("audio.m4a").exists() || d.join("audio.wav").exists();
    if let Some(s) = active(|a| a.get(&id).cloned()) {
        let doc = hold(&s).doc.clone();
        return Ok(Full { view: view(&s), doc, audio: false, can_write: can_write() });
    }
    let meta = read(&d.join("meta.json")).ok_or("没有这份纪要")?;
    let doc = read(&d.join("doc.json")).unwrap_or_default();
    Ok(Full { view: View { meta, paused: false, percent: 0 }, doc, audio, can_write: can_write() })
}

#[tauri::command(async)]
pub fn minutes_audio(id: String) -> Result<tauri::ipc::Response> {
    let d = dir(&id)?;
    let bytes = std::fs::read(d.join("audio.m4a")).or_else(|_| std::fs::read(d.join("audio.wav"))).map_err(|_| "录音文件不在了")?;
    Ok(tauri::ipc::Response::new(bytes))
}

#[tauri::command(async)]
pub fn minutes_record(source: Source) -> Result<String> {
    record(source)
}

/// 录着的时候，页面按它画音量和时间。
#[tauri::command]
pub fn minutes_level(id: String) -> Option<(f32, i64)> {
    active(|a| a.get(&id).cloned()).map(|s| {
        let live = hold(&s);
        (live.ctl.level(), live.meta.ms)
    })
}

#[tauri::command]
pub fn minutes_pause(id: String, on: bool) {
    if let Some(s) = active(|a| a.get(&id).cloned()) {
        hold(&s).ctl.paused.store(on, Ordering::Relaxed);
        changed(&id);
    }
}

#[tauri::command]
pub fn minutes_stop(id: String) {
    if let Some(s) = active(|a| a.get(&id).cloned()) {
        hold(&s).ctl.stop.store(true, Ordering::Relaxed);
    }
}

#[tauri::command(async)]
pub fn minutes_import(path: Option<String>) -> Result<Option<String>> {
    let path = match path {
        Some(p) => PathBuf::from(p),
        None => match pick()? {
            Some(p) => p,
            None => return Ok(None),
        },
    };
    let title = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    take_file(path, title).map(Some)
}

fn pick() -> Result<Option<PathBuf>> {
    use windows::core::w;
    use windows::Win32::System::Com::*;
    use windows::Win32::UI::Shell::{Common::COMDLG_FILTERSPEC, FileOpenDialog, IFileOpenDialog, SIGDN_FILESYSPATH};
    let owner = APP.get().and_then(|a| a.get_webview_window("main")).and_then(|w| w.hwnd().ok()).map(|h| h.0 as isize).unwrap_or(0);
    // 系统的选文件窗口要在单独的单线程公寓里开。
    std::thread::spawn(move || unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let out = (|| -> windows::core::Result<Option<PathBuf>> {
            let d: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
            d.SetFileTypes(&[
                COMDLG_FILTERSPEC { pszName: w!("录音和视频"), pszSpec: w!("*.m4a;*.mp3;*.wav;*.aac;*.flac;*.wma;*.mp4;*.mov;*.mkv;*.webm;*.avi;*.wmv;*.3gp;*.amr;*.ogg;*.opus") },
                COMDLG_FILTERSPEC { pszName: w!("所有文件"), pszSpec: w!("*.*") },
            ])?;
            if d.Show(Some(windows::Win32::Foundation::HWND(owner as *mut _))).is_err() {
                return Ok(None);
            }
            let name = d.GetResult()?.GetDisplayName(SIGDN_FILESYSPATH)?;
            let path = name.to_string().ok().map(PathBuf::from);
            CoTaskMemFree(Some(name.0 as *const _));
            Ok(path)
        })();
        CoUninitialize();
        out.map_err(|e| format!("打不开选文件窗口：{e}"))
    })
    .join()
    .unwrap_or_else(|_| Err("打不开选文件窗口".into()))
}

/// 改一条已经处理完的，或者正在处理的。
fn touch(id: &str, f: impl FnOnce(&mut Meta)) -> Result<()> {
    if let Some(s) = active(|a| a.get(id).cloned()) {
        f(&mut hold(&s).meta);
        save(&s);
        return Ok(());
    }
    let p = dir(id)?.join("meta.json");
    let mut meta: Meta = read(&p).ok_or("没有这份纪要")?;
    f(&mut meta);
    meta.updated = now_ms();
    write(&p, &meta)?;
    changed(&id);
    Ok(())
}

#[tauri::command(async)]
pub fn minutes_rename(id: String, title: String) -> Result<()> {
    let title = title.trim().to_string();
    if title.is_empty() {
        return Ok(());
    }
    touch(&id, |m| {
        m.title = title;
        m.named = true;
    })
}

#[tauri::command(async)]
pub fn minutes_delete(id: String) -> Result<()> {
    if active(|a| a.contains_key(&id)) {
        return Err("还在处理，等它弄完再删".into());
    }
    std::fs::remove_dir_all(dir(&id)?).map_err(|e| format!("没删掉：{e}"))?;
    changed(&id);
    Ok(())
}

/// 没写完的接着写；[again] 是全部重写一遍。转写不动。
#[tauri::command(async)]
pub fn minutes_write(id: String, again: bool) -> Result<()> {
    if !can_write() {
        return Err("写纪要要用 DeepSeek：在设置里填好 Key，并选「深度整理」".into());
    }
    if active(|a| a.contains_key(&id)) {
        return Err("还在处理".into());
    }
    let d = dir(&id)?;
    let meta: Meta = read(&d.join("meta.json")).ok_or("没有这份纪要")?;
    let mut doc: Doc = read(&d.join("doc.json")).ok_or("没有转写")?;
    if again {
        doc.blocks.clear();
        doc.summary = None;
        doc.noted = 0;
    }
    let s: Shared = Arc::new(Mutex::new(Live { meta: Meta { state: State::Working, note: String::new(), ..meta }, doc, ctl: Arc::default() }));
    active(|a| a.insert(id, s.clone()));
    save(&s);
    std::thread::spawn(move || finish(&s));
    Ok(())
}

/// 把最近 [days] 天（含今天）的听写历史写成一份回顾。只在用户点了才做：这些文字会发给 DeepSeek。
#[tauri::command(async)]
pub fn minutes_review(days: u32) -> Result<String> {
    use chrono::TimeZone;
    if !can_write() {
        return Err("写回顾要用 DeepSeek：在设置里填好 Key，并选「深度整理」".into());
    }
    if active(|a| a.values().any(|s| hold(s).meta.source == FROM_HISTORY)) {
        return Err("上一份回顾还在写".into());
    }
    let first = chrono::Local::now().date_naive() - chrono::Days::new(days.clamp(1, 31) as u64 - 1);
    let from = chrono::Local.from_local_datetime(&first.and_time(chrono::NaiveTime::MIN)).earliest().ok_or("日期不对")?.timestamp_millis();
    review_of(crate::history::said_since(from)?)
}

fn review_of(said: Vec<(i64, i64, String)>) -> Result<String> {
    let mut sentences: Vec<Sentence> = said
        .into_iter()
        .filter(|(_, _, t)| t.chars().count() > 3)
        .map(|(at, ms, text)| Sentence { id: 0, a: at, b: at + ms, text: text.split_whitespace().collect::<Vec<_>>().join(" ") })
        .collect();
    if sentences.iter().map(|s| s.text.chars().count()).sum::<usize>() < 100 {
        return Err("这段时间说的话太少，写不成回顾".into());
    }
    for (i, s) in sentences.iter_mut().enumerate() {
        s.id = i as u32 + 1;
    }
    let (id, s) = fresh(now_ms(), String::new(), FROM_HISTORY, State::Working)?;
    hold(&s).doc.sentences = sentences;
    save(&s);
    std::thread::spawn(move || process(&s));
    Ok(id)
}

/// 从录音重新转写一遍，纪要也跟着重写。
#[tauri::command(async)]
pub fn minutes_rehear(id: String) -> Result<()> {
    if active(|a| a.contains_key(&id)) {
        return Err("还在处理".into());
    }
    let d = dir(&id)?;
    let meta: Meta = read(&d.join("meta.json")).ok_or("没有这份纪要")?;
    let s: Shared = Arc::new(Mutex::new(Live { meta: Meta { state: State::Working, note: String::new(), ..meta }, doc: Doc::default(), ctl: Arc::default() }));
    active(|a| a.insert(id.clone(), s.clone()));
    let kept: Doc = read(&d.join("doc.json")).unwrap_or_default();
    std::thread::spawn(move || {
        if let Err(e) = ready(&s) {
            // 录音读不出来：原来的转写和纪要都不动。
            let mut live = hold(&s);
            live.doc = kept;
            live.meta.note = e;
            live.meta.state = State::Done;
            drop(live);
            save(&s);
            active(|a| a.remove(&id));
            changed(&id);
            return;
        }
        work_through(&s);
    });
    Ok(())
}

// ------------------------------------------------------------------ 手机

#[derive(Deserialize)]
struct Ask {
    /// 手机已有的纪要和它们的版本；手机上删掉的写成最大值，就不会再给它。
    have: HashMap<String, i64>,
    files: Vec<Offer>,
}
#[derive(Deserialize)]
struct Offer {
    id: String,
    bytes: u64,
}
const PHONE_MAX: u64 = 1024 * 1024 * 1024;

/// 手机直连一趟：收手机录的音，把纪要给它。
pub fn serve(io: &mut (impl std::io::Read + std::io::Write)) -> Result<()> {
    let ask: Ask = crate::lan::receive(io, 1024 * 1024)?;
    let want: Vec<&Offer> = ask.files.iter().filter(|f| f.bytes > 0 && f.bytes <= PHONE_MAX && dir(&f.id).is_ok_and(|d| !d.exists())).collect();
    let mut ids = Vec::new();
    let mut docs = Vec::new();
    let mut size = 0;
    for v in minutes_list() {
        ids.push(v.meta.id.clone());
        if v.meta.state == State::Recording || ask.have.get(&v.meta.id).is_some_and(|&u| u >= v.meta.updated) || docs.len() >= 40 {
            continue;
        }
        let Ok(mut full) = minutes_get(v.meta.id) else { continue };
        full.view.meta.file.clear();
        let text = serde_json::to_value(&full).map_err(|e| e.to_string())?;
        size += text.to_string().len();
        if size > 12 * 1024 * 1024 {
            break;
        }
        docs.push(text);
    }
    crate::lan::send(io, &serde_json::json!({ "ids": ids, "docs": docs, "want": want.iter().map(|f| &f.id).collect::<Vec<_>>() }))?;
    for f in want {
        let at: i64 = f.id.parse().map_err(|_| "编号不对")?;
        let part = ROOT.get().ok_or("还没准备好")?.join(format!("{}.part", f.id));
        let got = std::fs::File::create(&part).and_then(|mut out| std::io::copy(&mut std::io::Read::take(&mut *io, f.bytes), &mut out));
        if !matches!(got, Ok(n) if n == f.bytes) {
            let _ = std::fs::remove_file(&part);
            return Err("手机录音没传完".into());
        }
        let (id, s) = fresh(at, String::new(), "phone", State::Working)?;
        let file = dir(&id)?.join("source.aac");
        if let Err(e) = std::fs::rename(&part, &file) {
            drop_new(&id);
            return Err(e.to_string());
        }
        hold(&s).meta.file = file.to_string_lossy().into_owned();
        save(&s);
        std::thread::spawn(move || process(&s));
        crate::lan::send(io, &serde_json::json!({ "ok": true }))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 手机送一段来、取回纪要；已有的不再要，删掉的不再给。
    #[test]
    fn phone_round_trip() {
        struct Pipe(std::io::Cursor<Vec<u8>>, Vec<u8>);
        impl std::io::Read for Pipe {
            fn read(&mut self, b: &mut [u8]) -> std::io::Result<usize> { self.0.read(b) }
        }
        impl std::io::Write for Pipe {
            fn write(&mut self, b: &[u8]) -> std::io::Result<usize> { self.1.extend_from_slice(b); Ok(b.len()) }
            fn flush(&mut self) -> std::io::Result<()> { Ok(()) }
        }
        let tmp = tempfile::tempdir().unwrap();
        ROOT.set(tmp.path().to_path_buf()).unwrap();
        for (id, updated) in [("100", 5), ("200", 9), ("300", 7)] {
            std::fs::create_dir_all(dir(id).unwrap()).unwrap();
            let meta = Meta { id: id.into(), created: 1, updated, ..Default::default() };
            write(&dir(id).unwrap().join("meta.json"), &meta).unwrap();
        }
        let mut input = Vec::new();
        crate::lan::send(&mut input, &serde_json::json!({
            "have": { "100": 5, "200": 1, "300": i64::MAX },
            "files": [{ "id": "100", "bytes": 3 }, { "id": "..", "bytes": 3 }, { "id": "400", "bytes": 4 }]
        })).unwrap();
        input.extend_from_slice(b"abcd");
        let mut io = Pipe(std::io::Cursor::new(input), Vec::new());
        serve(&mut io).unwrap();
        let mut out = std::io::Cursor::new(io.1);
        let r: serde_json::Value = crate::lan::receive(&mut out, 1 << 20).unwrap();
        assert_eq!(r["want"], serde_json::json!(["400"]));
        assert_eq!(r["docs"].as_array().unwrap().iter().map(|d| d["id"].as_str().unwrap()).collect::<Vec<_>>(), ["200"]);
        assert_eq!(r["ids"].as_array().unwrap().len(), 3);
        assert!(dir("400").unwrap().exists() && dir("../x").is_err());
        // 传来的不是声音：留下一条说明，不崩。
        for _ in 0..100 {
            if !active(|a| a.contains_key("400")) { break }
            std::thread::sleep(Duration::from_millis(50));
        }
        let m: Meta = read(&dir("400").unwrap().join("meta.json")).unwrap();
        assert!(m.state == State::Done && !m.note.is_empty());
    }

    /// 同上，走的是回顾：`VALLEY_REVIEW_IN` 是 `[[时刻, 时长, 文字], …]`。
    #[test]
    #[ignore]
    fn whole_review() {
        let (Some(input), Some(out)) = (std::env::var_os("VALLEY_REVIEW_IN"), std::env::var_os("VALLEY_MINUTES_OUT")) else { return };
        crate::config::init(PathBuf::from(std::env::var_os("APPDATA").unwrap()).join("local.valley.voice"));
        crate::dict::init();
        ROOT.set(PathBuf::from(out)).unwrap();
        let id = review_of(read(Path::new(&input)).unwrap()).unwrap();
        while active(|a| a.contains_key(&id)) {
            std::thread::sleep(Duration::from_millis(200));
        }
        let d = minutes_get(id).unwrap();
        println!("{} 条，{} 块，{:?}，{} 元", d.doc.sentences.len(), d.doc.blocks.len(), d.view.meta.note, d.view.meta.cost);
        assert!(d.doc.summary.is_some() && !d.doc.blocks.is_empty() && !d.audio);
    }

    /// 真的走一遍：`VALLEY_MINUTES_IN` 是音频，结果写进 `VALLEY_MINUTES_OUT`。用真识别引擎和真接口，平时不跑。
    #[test]
    #[ignore]
    fn whole_way() {
        let (Some(input), Some(out)) = (std::env::var_os("VALLEY_MINUTES_IN"), std::env::var_os("VALLEY_MINUTES_OUT")) else { return };
        crate::config::init(PathBuf::from(std::env::var_os("APPDATA").unwrap()).join("local.valley.voice"));
        crate::dict::init();
        ROOT.set(PathBuf::from(out)).unwrap();
        let t = Instant::now();
        let id = take_file(PathBuf::from(input), String::new()).unwrap();
        while active(|a| a.contains_key(&id)) {
            std::thread::sleep(Duration::from_millis(200));
        }
        let d = minutes_get(id).unwrap();
        println!("用时 {:?}，{} 句，{} 块，{:?}，{} 元", t.elapsed(), d.doc.sentences.len(), d.doc.blocks.len(), d.view.meta.note, d.view.meta.cost);
        assert!(d.audio && !d.doc.sentences.is_empty());
    }
}
