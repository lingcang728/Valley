use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use valley_text::screen::{deep_text, merge, pick_lines, DEEP_SCREEN_MAX};
#[cfg(test)]
use valley_text::screen::MERGED_MAX;

pub(crate) type Snapshot = Arc<Snap>;

/// 一次录音的屏幕：录音期间每隔几秒重读一遍前台窗口，和之前读到的合并（滚走的内容也留着），
/// 松键后不再读。只在内存里，随这次录音丢弃。
#[derive(Default)]
pub(crate) struct Snap {
    screen: Mutex<Option<Arc<Screen>>>,
    merged: Mutex<crate::win::ScreenText>,
    stopped: AtomicBool,
}

impl Snap {
    pub fn get(&self) -> Option<Arc<Screen>> {
        self.screen.lock().unwrap().clone()
    }

    pub fn set(&self, screen: Screen) {
        *self.screen.lock().unwrap() = Some(Arc::new(screen));
    }

    /// 录音结束（松键或取消）：后台不再重读。
    pub fn stop(&self) {
        self.stopped.store(true, Ordering::Release);
    }

    fn live(&self) -> bool {
        !self.stopped.load(Ordering::Acquire)
    }

    fn add(&self, t: crate::win::ScreenText, ms: u32) {
        let mut merged = self.merged.lock().unwrap();
        merge(&mut merged, t);
        let reads = self.get().map_or(0, |s| s.reads) + 1;
        let chars = [&merged.title,&merged.before,&merged.after,&merged.visible].iter().map(|s| s.chars().count()).sum();
        self.set(Screen { chars, ms, reads });
    }

    /// 发给深度润色的屏幕文字，可见文字超出预算时按和这次口述的相关度挑行（见 `pick_lines`）。
    pub fn deep_for(&self, dictation: &str) -> String {
        deep_text(&self.merged.lock().unwrap(), dictation)
    }
}

#[derive(Default, Debug)]
pub(crate) struct Screen {
    /// 诊断用：读到多少字、用了多久。不存原文。
    pub chars: usize,
    pub ms: u32,
    /// 这次录音读了几遍屏幕。
    pub reads: u32,
}
/// 录音期间两次读屏的间隔（上一遍读完起算）。一遍约 1.2～1.4 秒，都在后台线程。
const REREAD: std::time::Duration = std::time::Duration::from_secs(3);
/// 一次录音最多重读这么久，防止忘了松键时一直读。
const READ_FOR: std::time::Duration = std::time::Duration::from_secs(600);

pub(crate) fn capture(hwnd: isize) -> Snapshot {
    use std::sync::{Condvar, Weak};
    use std::time::{Duration, Instant};
    type Job = (isize, Weak<Snap>, Instant);
    // UIA 的跨进程调用可能卡住：只有一个读屏线程，录音和整理都不等它。新录音直接顶掉旧的。
    static SLOT: Mutex<Option<Job>> = Mutex::new(None);
    static WAKE: Condvar = Condvar::new();
    static WORKER: OnceLock<()> = OnceLock::new();
    WORKER.get_or_init(|| {
        let _ = std::thread::Builder::new()
            .name("visible-terms".into())
            .spawn(|| {
                let Some(uia) = crate::win::Uia::new() else {
                    return;
                };
                uia.relax_timeouts();
                let mut current: Option<Job> = None;
                let mut next = Instant::now();
                loop {
                    {
                        let mut slot = SLOT.lock().unwrap();
                        loop {
                            if let Some(job) = slot.take() {
                                current = Some(job);
                                break;
                            }
                            if current.is_none() {
                                slot = WAKE.wait(slot).unwrap();
                                continue;
                            }
                            let now = Instant::now();
                            if now >= next { break; }
                            slot = WAKE.wait_timeout(slot, next - now).unwrap().0;
                        }
                    }
                    let Some((window, sink, since)) = current.clone() else { continue };
                    let Some(snap) = sink.upgrade().filter(|s| s.live() && since.elapsed() < READ_FOR) else {
                        current = None;
                        continue;
                    };
                    let t0 = Instant::now();
                    // 第一次碰这个窗口：先打招呼让 Chromium 建无障碍树，等它建好再读（Typeless 等 30 ms，这里在后台多等一点）。
                    if crate::win::wake_accessibility(window) {
                        std::thread::sleep(Duration::from_millis(250));
                    }
                    // 大的 Electron 窗口 500 ms 常读不完（2026-12-15 短句一个词都没取到），给 2.5 秒。
                    if let Some(text) = uia.screen_text(window, t0 + Duration::from_millis(2500)) {
                        if snap.live() || snap.get().is_none() {
                            snap.add(text, t0.elapsed().as_millis() as u32);
                        }
                    }
                    next = Instant::now() + REREAD;
                }
            });
    });
    let snapshot = Snapshot::default();
    *SLOT.lock().unwrap() = Some((hwnd, Arc::downgrade(&snapshot), Instant::now()));
    WAKE.notify_one();
    snapshot
}
pub(crate) fn probe(chunk: &str) -> serde_json::Value {
    use std::time::{Duration, Instant};
    let Some(uia) = crate::win::Uia::new() else { return serde_json::json!({"error": "uia"}) };
    uia.relax_timeouts();
    let window = crate::win::foreground();
    let t0 = Instant::now();
    let woke = crate::win::wake_accessibility(window);
    if woke {
        std::thread::sleep(Duration::from_millis(250));
    }
    let Some(t) = uia.screen_text(window, Instant::now() + Duration::from_millis(2500)) else {
        return serde_json::json!({"error": "no text", "class": crate::win::class_name(window)});
    };
    let picked = pick_lines(&t.visible, chunk, DEEP_SCREEN_MAX);
    serde_json::json!({
        "class": crate::win::class_name(window), "woke": woke, "ms": t0.elapsed().as_millis(),
        "deep_chars": deep_text(&t,chunk).chars().count(), "picked_lines":picked.lines().count()
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn deep_screen_text_is_capped_and_skips_secrets() {
        let t = crate::win::ScreenText {
            title: "山谷 - Claude".into(),
            before: "前面的话".into(),
            after: String::new(),
            visible: format!("{}\n密码 hunter2\nhttps://x.y/z\n<input>最后一行鼠标宏</input>", "旧".repeat(9000)),
        };
        let s = deep_text(&t, "");
        assert!(s.chars().count() <= DEEP_SCREEN_MAX + 8, "{}", s.chars().count());
        assert!(s.starts_with("窗口：山谷 - Claude\n光标前：前面的话\n屏幕："));
        assert!(s.ends_with("input 最后一行鼠标宏 /input"), "{}", s.chars().rev().take(30).collect::<String>());
        assert!(!s.contains("hunter2") && !s.contains("https"));
    }

    #[test]
    fn rereads_keep_scrolled_away_lines_and_put_the_newest_last() {
        let t = |v: &str, before: &str| crate::win::ScreenText { title: "窗口".into(), before: before.into(), after: String::new(), visible: v.into() };
        let snap = Snap::default();
        snap.add(t("第一行\n第二行\n第三行", "旧光标"), 10);
        snap.add(t("第二行\n第三行\n第四行", "新光标"), 20);
        let screen = snap.get().unwrap();
        assert_eq!(screen.reads, 2);
        assert_eq!(screen.ms, 20);
        assert!(snap.deep_for("").ends_with("屏幕：第一行\n第二行\n第三行\n第四行"), "{}", snap.deep_for(""));
        assert!(snap.deep_for("").contains("光标前：新光标") && !snap.deep_for("").contains("旧光标"));
        // 合并后的可见文字有上限，超了丢最早的
        snap.add(t(&"新".repeat(MERGED_MAX + 50), ""), 30);
        let merged = snap.merged.lock().unwrap();
        assert_eq!(merged.visible.chars().count(), MERGED_MAX);
        assert!(merged.visible.chars().all(|c| c == '新'));
    }

    #[test]
    fn long_screens_keep_the_lines_the_dictation_talks_about() {
        // 2026-12-15：说话时看着的那段在中间，后来又往上滚了很多；只留最后一段会把它截掉。
        let filler = |tag: &str| (0..40).map(|i| format!("{tag}第{i}行随便聊点别的天气不错我们下午去吃饭")).collect::<Vec<_>>().join("\n");
        let visible = format!("{}\n之前用 flash 时没关思考，40 块里截断了 36 块，记录在 eval/distill_targets.py\n录音期间持续读屏幕，读屏合并测试\n{}", filler("上"), filler("下"));
        let dictation = "之前Flash没关思考，四块阶段三十六块记录在Evil Distill Gun Targets点py里面。不知道是毒品原因";
        let picked = pick_lines(&visible, dictation, 600);
        assert!(picked.chars().count() <= 600);
        assert!(picked.contains("40 块里截断了 36 块"), "{picked}");
        assert!(picked.contains("读屏合并测试"), "{picked}");
        // 剩下的空间给最靠下的行，并且按原来的顺序
        assert!(picked.ends_with("下第39行随便聊点别的天气不错我们下午去吃饭"));
        assert!(picked.find("截断").unwrap() < picked.find("读屏合并").unwrap());
        // 没有口述或放得下时和以前一样
        assert_eq!(pick_lines("短\n屏幕", "随便", 600), "短\n屏幕");
        assert!(pick_lines(&visible, "", 600).ends_with("下第39行随便聊点别的天气不错我们下午去吃饭"));
    }
}
