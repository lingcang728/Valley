//! 山谷和 Typeless 打交道的地方都在这里。Typeless 订阅到期时把 `config.json` 的 `typeless` 关掉，
//! 下面这些就一起停（已经导入历史库的记录留着）：
//! - 后台跟录：共用说话键（键盘钩子看 `shared()`），山谷收尾时拦下它晚到的那次粘贴；
//! - 山谷录音和等结果时藏起它的录音条，胶囊左边画个小球表示它也在录（`bar`）；
//! - 只读导入它的历史、读它的录音给历史页播放（`history`）。

mod bar;
mod demo;
pub(crate) use demo::Pair;
pub(crate) mod history;

pub use bar::{active as bar_active, on_change as on_bar};

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use crate::config::{Config, TypelessMode};
use crate::win;

/// 说话键和 Typeless 共用：不注册 RegisterHotKey、钩子里也不吞，Typeless 同样收得到。
static SHARED: AtomicBool = AtomicBool::new(false);
/// 隐藏 Typeless 原生录音条并拦截其晚到的自动粘贴（仅 `TypelessMode::Shadow` 启用）。
static HIDE_BAR: AtomicBool = AtomicBool::new(false);
/// 到这个时刻（`win::now_ms`）之前，别的程序注入的 Ctrl+V 吞掉——Typeless 比山谷晚 5 秒左右才出结果，
/// 不拦的话你已经发送了它又贴一遍。真人按的 Ctrl+V 不带 LLKHF_INJECTED，山谷自己的带 OURS，都不受影响。
static PASTE_UNTIL: AtomicU64 = AtomicU64::new(0);

/// 本机装了 Typeless（有它的历史库）。
pub fn installed() -> bool {
    history::root().is_ok_and(|d| d.join("typeless.db").exists())
}

/// 当前生效的 Typeless 协同模式：未安装 Typeless 时一律视为 Off。
pub fn active_mode(cfg: &Config) -> TypelessMode {
    if installed() { cfg.typeless_mode() } else { TypelessMode::Off }
}

/// 兼容旧调用：是否开启了 Typeless 协同（`Shadow` 或 `Both`）。
pub fn enabled(cfg: &Config) -> bool {
    active_mode(cfg) != TypelessMode::Off
}

/// 设置变了以后调用，之后再换键盘钩子的绑定（`win::set_bindings` 会按它重注册热键）。
pub fn set_mode(mode: TypelessMode) {
    let on = mode != TypelessMode::Off;
    let hide = mode == TypelessMode::Shadow;
    SHARED.store(on, Ordering::Relaxed);
    HIDE_BAR.store(hide, Ordering::Relaxed);
    if hide {
        bar::restore();
    } else {
        allow_paste();
        bar::stop();
        bar::restore();
    }
}

#[inline]
pub(crate) fn shared() -> bool {
    SHARED.load(Ordering::Relaxed)
}

#[inline]
pub(crate) fn hiding() -> bool {
    HIDE_BAR.load(Ordering::Relaxed)
}

/// 双窗演示在两个指定的记事本窗口同时匹配时自动并排定位；
/// 普通窗口下按当前协同模式决定是否隐藏 Typeless 录音条（`Shadow` 隐藏，`Both` 保留原样）。
pub(crate) fn recording_started(pair: Option<Pair>) {
    if !shared() { return; }
    if let Some(p) = pair {
        allow_paste();
        bar::watch_until(u64::MAX, Some(p.right_x));
    } else if hiding() {
        bar::watch_until(u64::MAX, None);
    } else {
        allow_paste();
        bar::stop();
    }
}

/// 山谷这次录音结束（松键或取消）时调用：
/// - `Shadow`（非双窗）：从现在起 `ms` 毫秒内拦 Typeless 的那次粘贴，它的录音条也藏到那时。
/// - `Both` 或双窗演示：不拦粘贴，双窗时继续保持左右定位，普通窗口不干预 Typeless 录音条。
pub(crate) fn recording_ended(ms: u64, pair: Option<Pair>) {
    if !shared() { return; }
    let until = win::now_ms() + ms;
    if let Some(p) = pair {
        arm_paste(until, true);
        bar::watch_until(until, Some(p.right_x));
    } else if hiding() {
        arm_paste(until, false);
        bar::watch_until(until, None);
    } else {
        allow_paste();
        bar::stop();
    }
}

fn arm_paste(until: u64, demo: bool) {
    PASTE_UNTIL.store(if demo { 0 } else { until }, Ordering::Relaxed);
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
        let now = win::now_ms();
        arm_paste(now + 30_000, false);
        assert!(swallow_paste(now, true));
        // 吞到一次按下后只再留 0.8 秒吃抬键。
        assert!(swallow_paste(now + 500, false));
        assert!(!swallow_paste(now + 900, true));
        arm_paste(now + 30_000, false);
        arm_paste(now + 30_000, true);
        assert!(!swallow_paste(now, true));
        arm_paste(now + 30_000, false);
        allow_paste();
        assert!(!swallow_paste(win::now_ms(), true));
        // Both 模式共用热键但不隐藏也不拦粘贴。
        set_mode(TypelessMode::Both);
        assert!(shared() && !hiding());
        recording_ended(30_000, None);
        assert!(!swallow_paste(win::now_ms(), true));
        // Off 模式全关。
        set_mode(TypelessMode::Off);
        assert!(!shared() && !hiding());
        recording_ended(30_000, None);
        assert!(!swallow_paste(win::now_ms(), true));
    }
}
