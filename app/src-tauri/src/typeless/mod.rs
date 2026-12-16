//! 山谷和 Typeless 打交道的地方都在这里。Typeless 订阅到期时把 `config.json` 的 `typeless` 关掉，
//! 下面这些就一起停（已经导入历史库的记录留着）：
//! - 后台跟录：共用说话键（键盘钩子看 `shared()`），山谷收尾时拦下它晚到的那次粘贴；
//! - 山谷录音和等结果时藏起它的录音条，胶囊左边画个小球表示它也在录（`bar`）；
//! - 只读导入它的历史、读它的录音给历史页播放（`history`）。

mod bar;
pub(crate) mod history;

pub use bar::{active as bar_active, on_change as on_bar};

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use crate::config::Config;
use crate::win;

/// 说话键和 Typeless 共用：不注册 RegisterHotKey、钩子里也不吞，Typeless 同样收得到。
static SHARED: AtomicBool = AtomicBool::new(false);
/// 到这个时刻（`win::now_ms`）之前，别的程序注入的 Ctrl+V 吞掉——Typeless 比山谷晚 5 秒左右才出结果，
/// 不拦的话你已经发送了它又贴一遍。真人按的 Ctrl+V 不带 LLKHF_INJECTED，山谷自己的带 OURS，都不受影响。
static PASTE_UNTIL: AtomicU64 = AtomicU64::new(0);

/// 本机装了 Typeless（有它的历史库）。
pub fn installed() -> bool {
    history::root().is_ok_and(|d| d.join("typeless.db").exists())
}

/// Typeless 在后台跟录（用户 2026-12-15 定）：总开关开着、保存听写历史、本机又装了 Typeless 时，
/// 两边共用说话键，历史页 / 洞察页攒双录对照，山谷拦下 Typeless 晚到的粘贴。
pub fn enabled(cfg: &Config) -> bool {
    cfg.typeless && cfg.keep_history && installed()
}

/// 设置变了以后调用，之后再换键盘钩子的绑定（`win::set_bindings` 会按它重注册热键）。
pub fn set_shared(on: bool) {
    SHARED.store(on, Ordering::Relaxed);
    if on { bar::restore(); }
}

#[inline]
pub(crate) fn shared() -> bool {
    SHARED.load(Ordering::Relaxed)
}

/// 山谷开始录音（麦克风已打开）：Typeless 的录音条一撑开就藏。
pub fn recording_started() {
    if shared() {
        bar::hide_until(u64::MAX);
    }
}

/// 山谷这次录音结束（松键或取消）时调用：从现在起 `ms` 毫秒内拦 Typeless 的那次粘贴，它的录音条也藏到那时。
pub fn recording_ended(ms: u64) {
    if shared() {
        let until = win::now_ms() + ms;
        PASTE_UNTIL.store(until, Ordering::Relaxed);
        bar::hide_until(until);
    }
}

/// 山谷用说话键开始的录音被 × 或 Esc 取消时调用（点按模式）：Typeless 那边还在录——Esc 被山谷吞了，
/// × 它收不到——以前要等下次按说话键才停，从此两边一个开一个关，它的条又藏着看不见。
/// 替用户按一下说话键让它也停下，它出的结果被上面的拦截吞掉。不发 Esc：前台程序也会收到（Claude Code 里是打断）。
pub fn stop_recording(talk: Vec<u32>) {
    if shared() {
        std::thread::spawn(move || if bar::busy() { win::tap_keys(&talk) });
    }
}

/// 山谷这次没出字（识别出错、没听到说话、录音太短）时调用：撤掉拦截，让 Typeless 那次粘贴照常上屏兜底。
/// 拦截照旧在松键时就挂上，不改成成功后才挂：Typeless 有时 1.5 秒就到，会抢在山谷前面。
/// 用户按 × 取消、密码框、焦点变了只出卡片，这几种照旧拦（用户 2026-12-16 定）。
pub fn allow_paste() {
    PASTE_UNTIL.store(0, Ordering::Relaxed);
}

/// 键盘钩子看到别的程序注入的 Ctrl+V 时调用，返回 true 就吞掉。零分配。
/// 吞掉第一次按下后只再留 0.8 秒吃掉它的抬键，免得误伤别的程序。
#[inline]
pub(crate) fn swallow_paste(now: u64, down: bool) -> bool {
    if now >= PASTE_UNTIL.load(Ordering::Relaxed) {
        return false;
    }
    if down {
        PASTE_UNTIL.fetch_min(now + 800, Ordering::Relaxed);
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paste_block_lasts_until_allowed_or_first_paste() {
        set_shared(true);
        let now = win::now_ms();
        recording_ended(30_000);
        assert!(swallow_paste(now, true));
        // 吞到一次按下后只再留 0.8 秒吃抬键。
        assert!(swallow_paste(now + 500, false));
        assert!(!swallow_paste(now + 900, true));
        recording_ended(30_000);
        allow_paste();
        assert!(!swallow_paste(win::now_ms(), true));
        set_shared(false);
        recording_ended(30_000);
        assert!(!swallow_paste(win::now_ms(), true));
    }
}
