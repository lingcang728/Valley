//! 山谷和 Typeless 打交道的地方都在这里。Typeless 订阅到期时把 `config.json` 的 `typeless_mode` 切到 `off`，
//! 下面这些就一起停（已经导入历史库的记录留着）：
//! - 后台跟录：共用说话键（键盘钩子看 `shared()`），按单次听写会话管理隐藏、补停和晚到粘贴拦截；
//! - 窗口与录麦监测：通过 `bar` 隐藏 `Status` 窗口、借助 WASAPI 区分「录麦中」与「整理中」、胶囊左边画小球；
//! - 只读导入它的历史、读它的录音给历史页播放（`history`）。

mod bar;
pub(crate) mod history;

pub use bar::{active as bar_active, on_change as on_bar, on_paste_latency};

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};

use crate::config::{Config, TypelessMode};
use crate::win;

/// 本机实测（全量 385/385 次）Typeless 注入 `Ctrl+V` 时 `dwExtraInfo` 低 16 位恒为 `0x4C45`。
pub(crate) const TYPELESS_PASTE_TAG_LOW16: usize = 0x4C45;

/// 录音是以什么方式结束的（决定 Typeless 是否同样收到了说话键）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum EndedBy {
    /// 通过共用说话键结束（按住松键或点按再按一次）。
    TalkKey,
    /// 通过胶囊 `✓`、`×` 或 `Esc` 结束（Typeless 没收到说话键）。
    UiOrEsc,
}

/// 说话键和 Typeless 共用：不注册 RegisterHotKey、钩子里也不吞，Typeless 同样收得到。
static SHARED: AtomicBool = AtomicBool::new(false);
/// 隐藏 Typeless 原生录音条并拦截其晚到的自动粘贴（仅 `TypelessMode::Shadow` 启用）。
static HIDE_BAR: AtomicBool = AtomicBool::new(false);

/// 锁自由（hook 热路径零分配/零阻塞）的粘贴拦截状态：
/// - `PASTE_COUNT`：当前待吞掉的 Typeless 晚到粘贴次数（支持连录重叠不互冲）；
/// - `PASTE_UNTIL`：拦截窗口最晚截止时间（`fetch_max` 推进，短录音绝不盖短长录音残留窗口）；
/// - `PASTE_TAIL_UNTIL`：吞掉某次 `VK_V↓` 后 450ms 内吃掉配对的 `VK_V↑`；
/// - `LATEST_ARMED_SESSION`：最近一次挂载拦截的会话编号，`allow_paste_for(id)` 只撤自己那一次；
/// - `SEEN_TYPELESS_TAG`：本进程已见过 `0x4C45` 标签，之后绝不误伤无标签的其他工具。
static PASTE_COUNT: AtomicU32 = AtomicU32::new(0);
static PASTE_UNTIL: AtomicU64 = AtomicU64::new(0);
static PASTE_TAIL_UNTIL: AtomicU64 = AtomicU64::new(0);
static LATEST_ARMED_SESSION: AtomicU64 = AtomicU64::new(0);
static SEEN_TYPELESS_TAG: AtomicBool = AtomicBool::new(false);
/// 无锁记录最近一次结束会话的时间戳与历史条目起点，供钩子线程吞到 `0x4C45` 时零分配算出真实上屏耗时，
/// 交给后台 `bar` 线程落盘到对应山谷条目的 `meta_json.typeless_paste_ms`。
static LAST_ENDED_AT: AtomicU64 = AtomicU64::new(0);
static LAST_ENTRY_STARTED: AtomicU64 = AtomicU64::new(0);
static PENDING_PASTE_STARTED: AtomicU64 = AtomicU64::new(0);
static PENDING_PASTE_MS: AtomicU64 = AtomicU64::new(0);

/// 判断某个注入键盘事件是否带有 Typeless 粘贴签名（`0x4C45`）。
#[inline]
pub(crate) fn is_typeless_paste_tag(extra_info: usize) -> bool {
    (extra_info & 0xFFFF) == TYPELESS_PASTE_TAG_LOW16
}

/// 本机装了 Typeless（有它的历史库）。
pub fn installed() -> bool {
    history::root().is_ok_and(|d| d.join("typeless.db").exists())
}

/// 当前生效的 Typeless 协同模式：未安装 Typeless 时一律视为 Off。
pub fn active_mode(cfg: &Config) -> TypelessMode {
    if installed() {
        cfg.typeless_mode()
    } else {
        TypelessMode::Off
    }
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
        clear_paste_guard();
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

/// 开始一段山谷录音。只有通过共用说话键开始（`shared_triggered == true`）才进入 Typeless 隐藏协同；
/// 悬浮球独立录音绝不干扰 Typeless，也不覆盖前一段尚未到来的晚到粘贴保护。
pub(crate) fn session_started(session_id: u64, shared_triggered: bool) {
    if !shared_triggered || !shared() {
        return;
    }
    if hiding() {
        bar::on_session_started(session_id);
    } else {
        clear_paste_guard();
        bar::stop();
    }
}

/// 结束一段山谷录音（松键、点 `✓`、按 `×`/`Esc` 或误触取消）：
/// - `Shadow`：为本会话挂上晚到粘贴拦截，并交给 `bar` 按真实录麦状态决定持续隐藏、单次确认补停或早报显形；
/// - `Both` / `Off` / 悬浮球独立录音：不干预。
pub(crate) fn session_ended(
    session_id: u64,
    entry_started: i64,
    shared_triggered: bool,
    by: EndedBy,
    toggle: bool,
    talk_keys: Vec<u32>,
    audio_ms: u64,
) {
    if !shared_triggered || !shared() {
        return;
    }
    if hiding() {
        let ttl = (20_000 + audio_ms / 5).clamp(45_000, 120_000);
        arm_paste_session(session_id, entry_started, win::now_ms(), ttl);
        bar::on_session_ended(session_id, by, toggle, talk_keys, audio_ms);
    } else {
        clear_paste_guard();
        bar::stop();
    }
}

fn arm_paste_session(session_id: u64, entry_started: i64, now: u64, ttl_ms: u64) {
    // 若旧窗口已经彻底过期，先归零残留计数再挂载本次，防止未粘贴的空录音把计数永久顶高。
    if now >= PASTE_UNTIL.load(Ordering::Acquire) {
        PASTE_COUNT.store(0, Ordering::Release);
    }
    // 最多允许同时保留 2 个待吞槽位（处理连录重叠，防无界累加）。
    let _ = PASTE_COUNT.try_update(Ordering::AcqRel, Ordering::Acquire, |c| Some((c + 1).min(2)));
    PASTE_UNTIL.fetch_max(now + ttl_ms, Ordering::AcqRel);
    LATEST_ARMED_SESSION.store(session_id, Ordering::Release);
    LAST_ENDED_AT.store(now, Ordering::Release);
    LAST_ENTRY_STARTED.store(entry_started.max(0) as u64, Ordering::Release);
}

fn clear_paste_guard() {
    PASTE_COUNT.store(0, Ordering::Release);
    PASTE_UNTIL.store(0, Ordering::Release);
    PASTE_TAIL_UNTIL.store(0, Ordering::Release);
    LATEST_ARMED_SESSION.store(0, Ordering::Release);
    LAST_ENDED_AT.store(0, Ordering::Release);
    LAST_ENTRY_STARTED.store(0, Ordering::Release);
}

/// 供 `bar` 后台线程取出刚观测到的精确 Typeless 上屏耗时（零阻塞交接）。
pub(super) fn take_pending_paste_ms() -> Option<(i64, u64)> {
    let started = PENDING_PASTE_STARTED.swap(0, Ordering::AcqRel);
    if started == 0 {
        return None;
    }
    Some((started as i64, PENDING_PASTE_MS.load(Ordering::Acquire)))
}

/// 山谷这次没出字（识别出错、没听到说话、录音太短）时调用：只撤掉这一会话的粘贴拦截，
/// 让 Typeless 那次粘贴照常上屏兜底，同时不破坏前一段尚未到达的粘贴拦截。
pub(crate) fn allow_paste_for(session_id: u64) {
    if session_id == 0 {
        return;
    }
    if LATEST_ARMED_SESSION
        .compare_exchange(session_id, 0, Ordering::AcqRel, Ordering::Acquire)
        .is_ok()
    {
        let prev = PASTE_COUNT
            .try_update(Ordering::AcqRel, Ordering::Acquire, |c| Some(c.saturating_sub(1)))
            .unwrap_or(0);
        if prev <= 1 {
            PASTE_UNTIL.store(0, Ordering::Release);
        }
        bar::on_allow_paste(session_id);
    }
}

/// 当前是否处在拦 Typeless 晚到粘贴的窗口期内（供钩子重装避让用）。
#[inline]
pub(crate) fn paste_blocked() -> bool {
    let now = win::now_ms();
    (PASTE_COUNT.load(Ordering::Acquire) > 0 && now < PASTE_UNTIL.load(Ordering::Acquire))
        || now < PASTE_TAIL_UNTIL.load(Ordering::Acquire)
}

/// 当前 Typeless Status 窗口句柄（未运行时返回 0）。
pub(crate) fn status_hwnd() -> isize {
    bar::find().unwrap_or(0)
}

#[inline]
fn matches_typeless_paste_source(extra_info: usize, bar_active_recent: bool) -> bool {
    if is_typeless_paste_tag(extra_info) {
        SEEN_TYPELESS_TAG.store(true, Ordering::Relaxed);
        return true;
    }
    // 若未来 Typeless 升级去掉 0x4C45 标记改发 0：仅在尚未观测到 0x4C45 且 Typeless 条确实活跃过时兜底。
    // 带其他自定义标记（如鼠标宏/AHK 0x484B 等外部自动化工具）一律放行不误伤。
    extra_info == 0 && !SEEN_TYPELESS_TAG.load(Ordering::Relaxed) && bar_active_recent
}

/// 键盘钩子看到别的程序注入的 Ctrl+V 时调用，返回 true 就吞掉。零分配、无锁。
#[inline]
pub(crate) fn swallow_paste(now: u64, down: bool, extra_info: usize) -> bool {
    swallow_paste_with_bar(now, down, extra_info, bar::active_or_recent(now))
}

fn swallow_paste_with_bar(now: u64, down: bool, extra_info: usize, bar_active_recent: bool) -> bool {
    if !matches_typeless_paste_source(extra_info, bar_active_recent) {
        return false;
    }
    if !down {
        return now < PASTE_TAIL_UNTIL.load(Ordering::Acquire);
    }
    if now < PASTE_UNTIL.load(Ordering::Acquire) {
        let dec = PASTE_COUNT.try_update(Ordering::AcqRel, Ordering::Acquire, |c| c.checked_sub(1));
        if let Ok(prev) = dec {
            PASTE_TAIL_UNTIL.store(now + 450, Ordering::Release);
            // 仅在单槽无重叠时归属到本次历史条目，避免连录重叠张冠李戴。
            if prev == 1 {
                let started = LAST_ENTRY_STARTED.swap(0, Ordering::AcqRel);
                let ended_at = LAST_ENDED_AT.load(Ordering::Acquire);
                if started != 0 && ended_at != 0 && now >= ended_at {
                    let elapsed = now - ended_at;
                    if elapsed <= 120_000 {
                        PENDING_PASTE_MS.store(elapsed, Ordering::Release);
                        PENDING_PASTE_STARTED.store(started, Ordering::Release);
                    }
                }
            }
            if prev <= 1 {
                PASTE_UNTIL.store(0, Ordering::Release);
                LATEST_ARMED_SESSION.store(0, Ordering::Release);
            }
            bar::on_paste_swallowed();
            return true;
        }
    }
    now < PASTE_TAIL_UNTIL.load(Ordering::Acquire)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reset_test_state() {
        clear_paste_guard();
        SEEN_TYPELESS_TAG.store(false, Ordering::Relaxed);
    }

    #[test]
    fn paste_guard_identifies_typeless_supports_overlap_and_isolates_allow() {
        reset_test_state();
        let _ = take_pending_paste_ms();
        let now = 100_000u64;
        // 会话 1（长录音）结束，挂载拦截；连录会话 2 很快结束，两槽并存不互冲。
        arm_paste_session(1, 10_000, now, 60_000);
        arm_paste_session(2, 15_000, now + 5_000, 45_000);

        // 其他自动化工具（如 AHK 0x484B）的注入 Ctrl+V 绝不误伤。
        assert!(!swallow_paste_with_bar(now + 6_000, true, 0x484B, true));

        // 会话 1 晚到的 Typeless 粘贴（0x4C45）被吞掉，留下会话 2 的槽位。
        assert!(swallow_paste_with_bar(now + 7_000, true, 0x5450_4C45, true));
        assert!(swallow_paste_with_bar(now + 7_020, false, 0x5450_4C45, true));
        assert_eq!(PASTE_COUNT.load(Ordering::Acquire), 1);
        assert_eq!(take_pending_paste_ms(), None);

        // 若会话 2 山谷识别失败，allow_paste_for(2) 精准放行会话 2 的 Typeless 兜底粘贴。
        allow_paste_for(2);
        assert_eq!(PASTE_COUNT.load(Ordering::Acquire), 0);
        assert!(!swallow_paste_with_bar(now + 9_000, true, 0x5450_4C45, true));

        // 已见过 0x4C45 后，无标记（0）的第三方注入 Ctrl+V 也不误伤；单槽命中时记录精确上屏耗时。
        arm_paste_session(3, 30_000, now + 10_000, 45_000);
        assert!(!swallow_paste_with_bar(now + 11_000, true, 0, true));
        assert!(swallow_paste_with_bar(now + 12_350, true, 0x4C45, false));
        assert_eq!(take_pending_paste_ms(), Some((30_000, 2_350)));
        assert_eq!(take_pending_paste_ms(), None);

        // 悬浮球独立录音（shared_triggered=false）绝不挂载拦截。
        set_mode(TypelessMode::Shadow);
        clear_paste_guard();
        session_started(4, false);
        session_ended(4, 40_000, false, EndedBy::UiOrEsc, true, vec![0xA2, 0xA4], 3_000);
        assert_eq!(PASTE_COUNT.load(Ordering::Acquire), 0);

        // Both / Off 模式全停。
        set_mode(TypelessMode::Both);
        assert!(shared() && !hiding());
        session_ended(5, 50_000, true, EndedBy::TalkKey, true, vec![0xA2, 0xA4], 3_000);
        assert_eq!(PASTE_COUNT.load(Ordering::Acquire), 0);
        set_mode(TypelessMode::Off);
        assert!(!shared() && !hiding());
        reset_test_state();
    }
}
