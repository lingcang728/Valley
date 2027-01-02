//! 全局热键三层判定状态机（WH_KEYBOARD_LL / Raw Input / WM_HOTKEY）。
//! 所有热键状态收进可独立实例化的 [`HotkeyState`]：正式运行只有一个静态实例，测试各自创建互不干扰。
//! 钩子判定路径保持零堆分配、无阻塞锁、不调用 SendInput、不碰 UI 自动化。

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};

use windows::Win32::UI::Input::KeyboardAndMouse::{
    HOT_KEY_MODIFIERS, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, MOD_WIN, VK_CONTROL, VK_V,
};

use super::Key;

/// 山谷自己发出的按键带这个标记，钩子据此跳过。
pub(super) const OURS: usize = 0x5641_4C4C;
pub(super) const VK_ESC: u32 = 0x1B;
pub(super) const VK_ENTER: u32 = 0x0D;
pub(super) const VK_LMENU_U32: u32 = 0xA4;
pub(super) const VK_RMENU_U32: u32 = 0xA5;
pub(super) const VK_MENU_U32: u32 = 0x12;
pub(super) const VK_LCONTROL_U32: u32 = 0xA2;
pub(super) const VK_RCONTROL_U32: u32 = 0xA3;
pub(super) const VK_CONTROL_U32: u32 = 0x11;
pub(super) const VK_LSHIFT_U32: u32 = 0xA0;
pub(super) const VK_RSHIFT_U32: u32 = 0xA1;
pub(super) const VK_SHIFT_U32: u32 = 0x10;
pub(super) const VK_LWIN_U32: u32 = 0x5B;
pub(super) const VK_RWIN_U32: u32 = 0x5C;

pub(super) const HOTKEY_ID_TALK: i32 = 1;
pub(super) const HOTKEY_ID_PASTE: i32 = 2;

/// 说话键与粘贴键的最小去抖间隔（ms），防鼠标微动双击、宏重复或外部延迟回放误触发。
const TALK_DEBOUNCE_MS: u64 = 150;

#[inline]
pub(super) fn talk_debounced(last_ms: u64, now_ms: u64) -> bool {
    last_ms != 0 && now_ms.saturating_sub(last_ms) < TALK_DEBOUNCE_MS
}

#[inline]
fn bit(set: &[AtomicU64; 4], vk: u32) -> bool {
    let vk = (vk & 0xFF) as usize;
    set[vk / 64].load(Ordering::Relaxed) & (1u64 << (vk % 64)) != 0
}

#[inline]
fn set_bit(set: &[AtomicU64; 4], vk: u32, on: bool) {
    let vk = (vk & 0xFF) as usize;
    if on {
        set[vk / 64].fetch_or(1u64 << (vk % 64), Ordering::Relaxed);
    } else {
        set[vk / 64].fetch_and(!(1u64 << (vk % 64)), Ordering::Relaxed);
    }
}

#[inline]
fn clear_bits(set: &[AtomicU64; 4]) {
    for w in set {
        w.store(0, Ordering::Relaxed);
    }
}

#[inline]
fn down_count(set: &[AtomicU64; 4]) -> u32 {
    set.iter().map(|w| w.load(Ordering::Relaxed).count_ones()).sum()
}

pub fn pack(keys: &[u32]) -> u64 {
    keys.iter()
        .take(8)
        .enumerate()
        .fold(0u64, |acc, (i, &k)| acc | (((k & 0xFF) as u64) << (i * 8)))
}

#[inline]
pub(super) fn packed_len(p: u64) -> u32 {
    let mut n = 0u32;
    let mut x = p;
    while x != 0 {
        if (x & 0xFF) != 0 {
            n += 1;
        }
        x >>= 8;
    }
    n
}

#[inline]
pub(super) fn packed_contains(p: u64, vk: u32) -> bool {
    let target = vk & 0xFF;
    if target == 0 {
        return false;
    }
    let mut x = p;
    while x != 0 {
        if (x & 0xFF) as u32 == target {
            return true;
        }
        x >>= 8;
    }
    false
}

#[inline]
pub(super) fn packed_has_alt(p: u64) -> bool {
    packed_contains(p, VK_LMENU_U32)
        || packed_contains(p, VK_RMENU_U32)
        || packed_contains(p, VK_MENU_U32)
}

#[inline]
fn packed_all_down(p: u64, set: &[AtomicU64; 4]) -> bool {
    if p == 0 {
        return false;
    }
    let mut x = p;
    let mut any = false;
    while x != 0 {
        let k = (x & 0xFF) as u32;
        if k != 0 {
            any = true;
            if !bit(set, k) {
                return false;
            }
        }
        x >>= 8;
    }
    any
}

#[inline]
fn packed_complete(p: u64, vk: u32, set: &[AtomicU64; 4]) -> bool {
    let n = packed_len(p);
    n > 0 && packed_contains(p, vk) && packed_all_down(p, set) && down_count(set) == n
}

#[inline]
pub(super) fn should_release_talk_on_heal(talk: u64, raw_down: &[AtomicU64; 4]) -> bool {
    !packed_all_down(talk, raw_down)
}

/// 组合热键（≥2 键）所有按键必须来源一致（全为物理按键，或全为程序注入，如鼠标宏），
/// 防止用户按着物理 Alt 切窗时被 Typeless 晚到粘贴的注入 LCtrl 混拼出 `LCtrl+LAlt` 误开录音。
#[inline]
fn chord_source_consistent(p: u64, injected_set: &[AtomicU64; 4]) -> bool {
    if packed_len(p) <= 1 {
        return true;
    }
    let mut x = p;
    let mut any_phys = false;
    let mut any_inj = false;
    while x != 0 {
        let k = (x & 0xFF) as u32;
        x >>= 8;
        if k != 0 {
            if bit(injected_set, k) {
                any_inj = true;
            } else {
                any_phys = true;
            }
        }
    }
    !(any_phys && any_inj)
}

/// 只用来压住 Alt 菜单栏的空键，不代表按了别的键。
pub(super) fn is_dummy(vk: u32) -> bool {
    matches!(vk, 0xE8 | 0xFC | 0xFF)
}

/// 能参与快捷键组合（或会与热键冲突）的常规键盘键。
fn is_chord_key(vk: u32) -> bool {
    matches!(
        vk,
        0x08..=0x09   // Backspace, Tab
        | 0x0D        // Enter
        | 0x14        // CapsLock
        | 0x1B        // Esc
        | 0x20..=0x28 // Space, PgUp/Dn, End, Home, Arrows
        | 0x2D..=0x2E // Insert, Delete
        | 0x30..=0x39 // 0-9
        | 0x41..=0x5D // A-Z, LWin, RWin, Apps
        | 0x60..=0x6F // Numpad
        | 0x70..=0x7B // F1-F12
        | 0xA0..=0xA5 // L/R Shift, Ctrl, Alt
        | 0xBA..=0xC0 // ; = , - . / `
        | 0xDB..=0xDF // [ \ ] ' OEM_8
        | 0xE2        // OEM_102
    )
}

/// 只有在绑定里显式用了它，或是常规键盘组合键时，才写进 DOWN / RAW_DOWN 并参与误触取消判断。
#[inline]
pub(super) fn track_key(vk: u32, talk: u64, paste: u64) -> bool {
    is_chord_key(vk) || packed_contains(talk, vk) || packed_contains(paste, vk)
}

pub fn is_modifier(vk: u32) -> bool {
    matches!(vk, 0x10..=0x12 | 0xA0..=0xA5 | 0x5B | 0x5C)
}

/// 把打包后的绑定转换成 RegisterHotKey 参数：仅当包含至少一个修饰键且恰好一个普通键时才注册。
pub(super) fn packed_to_reg_hotkey(p: u64) -> Option<(HOT_KEY_MODIFIERS, u32)> {
    let mut mods = HOT_KEY_MODIFIERS(0);
    let mut main_vk = 0u32;
    let mut main_count = 0u32;
    let mut x = p;
    while x != 0 {
        let k = (x & 0xFF) as u32;
        x >>= 8;
        if k == 0 {
            continue;
        }
        match k {
            VK_LMENU_U32 | VK_RMENU_U32 | VK_MENU_U32 => mods |= MOD_ALT,
            VK_LCONTROL_U32 | VK_RCONTROL_U32 | VK_CONTROL_U32 => mods |= MOD_CONTROL,
            VK_LSHIFT_U32 | VK_RSHIFT_U32 | VK_SHIFT_U32 => mods |= MOD_SHIFT,
            VK_LWIN_U32 | VK_RWIN_U32 => mods |= MOD_WIN,
            _ => {
                main_vk = k;
                main_count += 1;
            }
        }
    }
    if mods.0 != 0 && main_count == 1 {
        Some((mods | MOD_NOREPEAT, main_vk))
    } else {
        None
    }
}

/// 校验 RegisterHotKey 触发时，左右修饰键是否与用户设定冲突（如绑了左 Alt，但用户实际只按了右 Alt）。
fn side_modifiers_compatible(p: u64, mut is_down: impl FnMut(u32) -> bool) -> bool {
    let pairs = [
        (VK_LMENU_U32, VK_RMENU_U32),
        (VK_LCONTROL_U32, VK_RCONTROL_U32),
        (VK_LSHIFT_U32, VK_RSHIFT_U32),
        (VK_LWIN_U32, VK_RWIN_U32),
    ];
    for (left, right) in pairs {
        let want_l = packed_contains(p, left);
        let want_r = packed_contains(p, right);
        if want_l && !want_r && is_down(right) && !is_down(left) {
            return false;
        }
        if want_r && !want_l && is_down(left) && !is_down(right) {
            return false;
        }
    }
    true
}

#[inline]
fn nz_ms32(now: u64) -> u32 {
    let v = now as u32;
    if v == 0 {
        1
    } else {
        v
    }
}

#[inline]
pub(super) fn hook_saw_event_at(seen: u32, now: u64) -> bool {
    seen != 0 && nz_ms32(now).wrapping_sub(seen) <= 80
}

#[inline]
pub(super) fn may_be_swallowed_downstream(
    k: u32,
    shared: bool,
    trigger_vk: u32,
    talk_active: bool,
    last_talk_ms: u64,
    now: u64,
) -> bool {
    if !shared || k == 0 || k != trigger_vk {
        return false;
    }
    talk_active || now.saturating_sub(last_talk_ms) < 3_000
}

/// 按键事件来源。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    /// WH_KEYBOARD_LL 低级键盘钩子。
    LowLevel { injected: bool, extra_info: usize },
    /// WM_INPUT 键盘 Raw Input（`device_present` 为 `!hDevice.is_invalid()`）。
    RawInput { device_present: bool },
    /// RegisterHotKey (WM_HOTKEY)。
    WmHotkey { id: i32 },
}

/// 送入热键状态机的单个按键事件。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeyInput {
    pub source: Source,
    pub vk: u32,
    pub down: bool,
    pub now_ms: u64,
}

/// 由外层注入的系统查询与上下文，避免热键状态机直接碰 Win32 或全局状态。
pub struct Env<F, G>
where
    F: FnMut(u32) -> bool,
    G: FnMut(u64, bool, usize) -> bool,
{
    pub busy: bool,
    pub typeless_shared: bool,
    pub is_typeless_paste_tag: fn(usize) -> bool,
    pub async_down: F,
    pub swallow_typeless_paste: G,
}

/// 单次按键判断的纯栈上输出（零堆分配）。
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Decision {
    /// 按顺序发给主控的按键事件（最多 2 个，例如先同步释放卡死的 TalkUp 再发新事件）。
    pub events: [Option<Key>; 2],
    /// 是否吞掉本次按键（WH_KEYBOARD_LL 返回 LRESULT(1)）。
    pub swallow: bool,
    /// 需要抑制 Alt 菜单栏激活（LL 钩子投递 WM_APP_SUPPRESS_ALT，Raw/WM_HOTKEY 直接发 0xE8）。
    pub suppress_alt: bool,
    /// Raw Input 发现主钩子静默或选择性漏键时请求自愈重装主钩子（参数为当前按下 vk 或 0）。
    pub heal_ll_hook: Option<u32>,
    /// 识别到 Typeless 正在粘贴 Ctrl+V，通知剪贴板模块。
    pub typeless_pasting: bool,
    /// 按下回车时的时间戳，更新 ENTER_AT。
    pub enter_at: Option<u32>,
    /// WM_HOTKEY 触发 TalkDown 后启动后台物理松键轮询（打包后的 talk）。
    pub poll_wm_hotkey_release: Option<u64>,
    /// 处于录键期，由外层处理 CAPTURE 锁：(vk, down, from_ll)。
    pub capture: Option<(u32, bool, bool)>,
    /// 需要写入 KEY_TRACE 的诊断记录：(vk, down, injected_extra)。
    pub trace: Option<(u32, bool, Option<usize>)>,
}

impl Decision {
    #[inline]
    fn push_event(&mut self, key: Key) {
        if self.events[0].is_none() {
            self.events[0] = Some(key);
        } else if self.events[1].is_none() {
            self.events[1] = Some(key);
        }
    }
}

/// 可独立创建的三层热键状态机（全原子字段，正式运行单实例，测试各建各的）。
pub struct HotkeyState {
    down: [AtomicU64; 4],
    down_injected: [AtomicU64; 4],
    raw_down: [AtomicU64; 4],
    swallowed: [AtomicU64; 4],
    talk: AtomicU64,
    paste: AtomicU64,
    talk_active: AtomicBool,
    talk_other: AtomicBool,
    last_hook_ms: AtomicU64,
    last_talk_fire_ms: AtomicU64,
    last_paste_fire_ms: AtomicU64,
    last_esc_fire_ms: AtomicU64,
    hook_seen_down_ms: [AtomicU32; 256],
    hook_seen_up_ms: [AtomicU32; 256],
    ours_until_ms: AtomicU64,
    talk_trigger_vk: AtomicU32,
    raw_owned_talk: AtomicBool,
    capturing: AtomicBool,
}

impl HotkeyState {
    pub const fn new() -> Self {
        Self {
            down: [const { AtomicU64::new(0) }; 4],
            down_injected: [const { AtomicU64::new(0) }; 4],
            raw_down: [const { AtomicU64::new(0) }; 4],
            swallowed: [const { AtomicU64::new(0) }; 4],
            talk: AtomicU64::new(0),
            paste: AtomicU64::new(0),
            talk_active: AtomicBool::new(false),
            talk_other: AtomicBool::new(false),
            last_hook_ms: AtomicU64::new(0),
            last_talk_fire_ms: AtomicU64::new(0),
            last_paste_fire_ms: AtomicU64::new(0),
            last_esc_fire_ms: AtomicU64::new(0),
            hook_seen_down_ms: [const { AtomicU32::new(0) }; 256],
            hook_seen_up_ms: [const { AtomicU32::new(0) }; 256],
            ours_until_ms: AtomicU64::new(0),
            talk_trigger_vk: AtomicU32::new(0),
            raw_owned_talk: AtomicBool::new(false),
            capturing: AtomicBool::new(false),
        }
    }

    pub fn set_bindings(&self, talk: &[u32], paste: &[u32]) {
        self.talk.store(pack(talk), Ordering::Relaxed);
        self.paste.store(pack(paste), Ordering::Relaxed);
        self.clear_tracking();
        self.talk_active.store(false, Ordering::Relaxed);
        self.talk_other.store(false, Ordering::Relaxed);
    }

    pub fn clear_tracking(&self) {
        clear_bits(&self.down);
        clear_bits(&self.down_injected);
        clear_bits(&self.raw_down);
        clear_bits(&self.swallowed);
        self.talk_trigger_vk.store(0, Ordering::Relaxed);
        self.raw_owned_talk.store(false, Ordering::Relaxed);
    }

    #[inline]
    pub fn talk_packed(&self) -> u64 {
        self.talk.load(Ordering::Relaxed)
    }

    #[inline]
    pub fn paste_packed(&self) -> u64 {
        self.paste.load(Ordering::Relaxed)
    }

    #[inline]
    pub fn set_capturing(&self, on: bool) {
        self.capturing.store(on, Ordering::SeqCst);
    }

    #[inline]
    pub fn is_capturing(&self) -> bool {
        self.capturing.load(Ordering::Relaxed)
    }

    #[inline]
    pub fn is_talk_active(&self) -> bool {
        self.talk_active.load(Ordering::Relaxed)
    }

    #[inline]
    pub fn clear_talk_active(&self) -> bool {
        self.talk_active.swap(false, Ordering::Relaxed)
    }

    #[inline]
    pub fn is_idle_keys(&self) -> bool {
        !self.capturing.load(Ordering::Relaxed)
            && !self.talk_active.load(Ordering::Relaxed)
            && down_count(&self.down) == 0
    }

    #[inline]
    pub fn mark_ours_until(&self, until_ms: u64) {
        self.ours_until_ms.fetch_max(until_ms, Ordering::Relaxed);
    }

    #[inline]
    pub fn set_down_bit(&self, vk: u32, on: bool) {
        set_bit(&self.down, vk, on);
    }

    #[inline]
    pub fn down_bit(&self, vk: u32) -> bool {
        bit(&self.down, vk)
    }

    #[inline]
    pub fn raw_down_bit(&self, vk: u32) -> bool {
        bit(&self.raw_down, vk)
    }

    #[inline]
    fn record_hook_seen(&self, vk: u32, down: bool, now: u64) {
        let arr = if down {
            &self.hook_seen_down_ms
        } else {
            &self.hook_seen_up_ms
        };
        arr[(vk & 0xFF) as usize].store(nz_ms32(now), Ordering::Relaxed);
    }

    #[inline]
    fn hook_saw_event(&self, vk: u32, down: bool, now: u64) -> bool {
        let arr = if down {
            &self.hook_seen_down_ms
        } else {
            &self.hook_seen_up_ms
        };
        hook_saw_event_at(arr[(vk & 0xFF) as usize].load(Ordering::Relaxed), now)
    }

    #[inline]
    fn may_be_swallowed_by_typeless(&self, k: u32, now: u64, typeless_shared: bool) -> bool {
        may_be_swallowed_downstream(
            k,
            typeless_shared,
            self.talk_trigger_vk.load(Ordering::Relaxed),
            self.talk_active.load(Ordering::Relaxed),
            self.last_talk_fire_ms.load(Ordering::Relaxed),
            now,
        )
    }

    /// O(活跃键数) 同步失效按键：清理漏掉抬起的键与卡死的 TALK_ACTIVE。
    fn sync_stale_down(
        &self,
        set: &[AtomicU64; 4],
        current_vk: u32,
        talk: u64,
        now: u64,
        typeless_shared: bool,
        async_down: &mut impl FnMut(u32) -> bool,
        out: &mut Decision,
    ) {
        for word_idx in 0..4 {
            let mut w = set[word_idx].load(Ordering::Relaxed);
            while w != 0 {
                let bit_idx = w.trailing_zeros();
                w &= w - 1;
                let k = (word_idx as u32) * 64 + bit_idx;
                if k == 0 || k == current_vk || self.may_be_swallowed_by_typeless(k, now, typeless_shared) {
                    continue;
                }
                if !async_down(k) {
                    set_bit(set, k, false);
                    set_bit(&self.down_injected, k, false);
                    set_bit(&self.swallowed, k, false);
                    if packed_contains(talk, k) && self.talk_active.swap(false, Ordering::Relaxed) {
                        self.raw_owned_talk.store(false, Ordering::Relaxed);
                        out.push_event(Key::TalkUp);
                    }
                }
            }
        }
        if self.talk_active.load(Ordering::Relaxed) && talk != 0 {
            let mut x = talk;
            while x != 0 {
                let k = (x & 0xFF) as u32;
                x >>= 8;
                if k != 0
                    && k != current_vk
                    && !self.may_be_swallowed_by_typeless(k, now, typeless_shared)
                    && !async_down(k)
                {
                    set_bit(set, k, false);
                    set_bit(&self.down_injected, k, false);
                    set_bit(&self.swallowed, k, false);
                    if self.talk_active.swap(false, Ordering::Relaxed) {
                        self.raw_owned_talk.store(false, Ordering::Relaxed);
                        out.push_event(Key::TalkUp);
                    }
                    break;
                }
            }
        }
    }

    /// Raw Input 触发主钩子重装时的状态对齐（返回是否需要补发 TalkUp）。
    pub fn sync_after_ll_heal(
        &self,
        current_vk: u32,
        now_ms: u64,
        typeless_shared: bool,
        mut async_down: impl FnMut(u32) -> bool,
    ) -> Option<Key> {
        let talk = self.talk.load(Ordering::Relaxed);
        let mut out = Decision::default();
        self.sync_stale_down(
            &self.raw_down,
            current_vk,
            talk,
            now_ms,
            typeless_shared,
            &mut async_down,
            &mut out,
        );
        for i in 0..4 {
            self.down[i].store(self.raw_down[i].load(Ordering::Relaxed), Ordering::Relaxed);
        }
        clear_bits(&self.down_injected);
        clear_bits(&self.swallowed);
        if should_release_talk_on_heal(talk, &self.raw_down) {
            self.talk_trigger_vk.store(0, Ordering::Relaxed);
            if self.talk_active.swap(false, Ordering::Relaxed) {
                self.raw_owned_talk.store(false, Ordering::Relaxed);
                out.push_event(Key::TalkUp);
            }
            self.talk_other.store(false, Ordering::Relaxed);
        }
        out.events[0]
    }

    /// 统一按键判定入口（零堆分配、无阻塞锁）。
    pub fn process<F, G>(&self, input: KeyInput, env: Env<F, G>) -> Decision
    where
        F: FnMut(u32) -> bool,
        G: FnMut(u64, bool, usize) -> bool,
    {
        match input.source {
            Source::LowLevel { injected, extra_info } => {
                self.process_ll(input.vk & 0xFF, input.down, input.now_ms, injected, extra_info, env)
            }
            Source::RawInput { device_present } => {
                self.process_raw(input.vk & 0xFF, input.down, input.now_ms, device_present, env)
            }
            Source::WmHotkey { id } => self.process_wm_hotkey(id, input.now_ms, env),
        }
    }

    fn process_ll<F, G>(
        &self,
        vk: u32,
        down: bool,
        now: u64,
        injected: bool,
        extra_info: usize,
        mut env: Env<F, G>,
    ) -> Decision
    where
        F: FnMut(u32) -> bool,
        G: FnMut(u64, bool, usize) -> bool,
    {
        let mut out = Decision::default();
        self.last_hook_ms.store(now, Ordering::Relaxed);
        self.record_hook_seen(vk, down, now);

        let talk = self.talk.load(Ordering::Relaxed);
        if injected && extra_info == OURS {
            if packed_contains(talk, vk) {
                out.trace = Some((vk, down, Some(OURS)));
            }
            return out;
        }
        if is_modifier(vk) || is_dummy(vk) || packed_contains(talk, vk) {
            out.trace = Some((vk, down, injected.then_some(extra_info)));
        }

        // Typeless 晚到粘贴的 Ctrl+V（含其自带的 LCtrl 修饰键）：
        if injected
            && (env.is_typeless_paste_tag)(extra_info)
            && matches!(vk, VK_LCONTROL_U32 | VK_RCONTROL_U32 | VK_CONTROL_U32)
        {
            return out;
        }
        if injected && down && vk == VK_V.0 as u32 && (env.is_typeless_paste_tag)(extra_info) {
            out.typeless_pasting = true;
        }
        if injected
            && vk == VK_V.0 as u32
            && (env.async_down)(VK_CONTROL.0 as u32)
            && (env.swallow_typeless_paste)(now, down, extra_info)
        {
            out.trace = Some((vk, down, Some(extra_info)));
            out.swallow = true;
            return out;
        }

        if self.capturing.load(Ordering::Relaxed) {
            if is_dummy(vk) {
                return out;
            }
            out.capture = Some((vk, down, true));
            return out;
        }

        let paste = self.paste.load(Ordering::Relaxed);

        if !down {
            set_bit(&self.down, vk, false);
            set_bit(&self.down_injected, vk, false);
            if self.talk_trigger_vk.load(Ordering::Relaxed) == vk {
                self.talk_trigger_vk.store(0, Ordering::Relaxed);
            }
            if packed_contains(talk, vk) && self.talk_active.swap(false, Ordering::Relaxed) {
                self.raw_owned_talk.store(false, Ordering::Relaxed);
                out.push_event(Key::TalkUp);
            }
            if bit(&self.swallowed, vk) {
                set_bit(&self.swallowed, vk, false);
                out.swallow = true;
            }
            return out;
        }

        if !track_key(vk, talk, paste) {
            return out;
        }

        if bit(&self.down, vk) {
            self.sync_stale_down(&self.down, vk, talk, now, env.typeless_shared, &mut env.async_down, &mut out);
            out.swallow = bit(&self.swallowed, vk);
            return out;
        }
        set_bit(&self.down, vk, true);
        set_bit(&self.down_injected, vk, injected);
        set_bit(&self.swallowed, vk, false);
        self.sync_stale_down(&self.down, vk, talk, now, env.typeless_shared, &mut env.async_down, &mut out);

        if vk == VK_ENTER {
            out.enter_at = Some(now as u32);
        }
        if vk == VK_ESC && env.busy {
            if now.saturating_sub(self.last_esc_fire_ms.load(Ordering::Relaxed)) >= 150 {
                self.last_esc_fire_ms.store(now, Ordering::Relaxed);
                out.push_event(Key::Esc);
            }
            set_bit(&self.swallowed, vk, true);
            out.swallow = true;
            return out;
        }
        if self.talk_active.load(Ordering::Relaxed)
            && !packed_contains(talk, vk)
            && !self.talk_other.swap(true, Ordering::Relaxed)
        {
            out.push_event(Key::TalkAbort);
        }

        let fire = |out: &mut Decision, k: Key, has_alt: bool| {
            if has_alt {
                out.suppress_alt = true;
            }
            out.push_event(k);
            if !is_modifier(vk) {
                set_bit(&self.swallowed, vk, true);
                out.swallow = true;
            }
        };

        if packed_complete(talk, vk, &self.down)
            && chord_source_consistent(talk, &self.down_injected)
            && !self.talk_active.load(Ordering::Relaxed)
        {
            if talk_debounced(self.last_talk_fire_ms.load(Ordering::Relaxed), now) {
                if !env.typeless_shared && !is_modifier(vk) {
                    set_bit(&self.swallowed, vk, true);
                    out.swallow = true;
                }
                return out;
            }
            self.last_talk_fire_ms.store(now, Ordering::Relaxed);
            self.talk_active.store(true, Ordering::Relaxed);
            self.talk_other.store(false, Ordering::Relaxed);
            self.raw_owned_talk.store(false, Ordering::Relaxed);
            if env.typeless_shared {
                self.talk_trigger_vk.store(vk, Ordering::Relaxed);
                out.push_event(Key::TalkDown);
                return out;
            }
            self.talk_trigger_vk.store(0, Ordering::Relaxed);
            fire(&mut out, Key::TalkDown, packed_has_alt(talk));
            return out;
        }
        if packed_complete(paste, vk, &self.down) {
            if now.saturating_sub(self.last_paste_fire_ms.load(Ordering::Relaxed)) >= 150 {
                self.last_paste_fire_ms.store(now, Ordering::Relaxed);
                fire(&mut out, Key::PasteLast, packed_has_alt(paste));
                return out;
            }
            if !is_modifier(vk) {
                set_bit(&self.swallowed, vk, true);
                out.swallow = true;
            }
        }
        out
    }

    fn process_raw<F, G>(
        &self,
        vk: u32,
        down: bool,
        now: u64,
        device_present: bool,
        mut env: Env<F, G>,
    ) -> Decision
    where
        F: FnMut(u32) -> bool,
        G: FnMut(u64, bool, usize) -> bool,
    {
        let mut out = Decision::default();
        // 山谷自己通过 SendInput 发出的按键（无设备句柄），绝不由 Raw Input 兜底回环触发。
        if !device_present && now < self.ours_until_ms.load(Ordering::Relaxed) {
            return out;
        }
        let talk = self.talk.load(Ordering::Relaxed);
        let paste = self.paste.load(Ordering::Relaxed);
        let capturing = self.capturing.load(Ordering::Relaxed);
        let tracked = if capturing { !is_dummy(vk) } else { track_key(vk, talk, paste) };
        let was_down = bit(&self.raw_down, vk);

        if !down {
            set_bit(&self.raw_down, vk, false);
        } else if tracked {
            set_bit(&self.raw_down, vk, true);
        }

        if !tracked {
            return out;
        }

        let hook_silent = now.saturating_sub(self.last_hook_ms.load(Ordering::Relaxed)) > 80;
        let hook_missed = !self.hook_saw_event(vk, down, now);
        let raw_talk_release =
            !down && self.raw_owned_talk.load(Ordering::Relaxed) && packed_contains(talk, vk);
        if !hook_silent && !hook_missed && !raw_talk_release {
            return out;
        }

        if hook_silent || hook_missed {
            out.heal_ll_hook = Some(if down { vk } else { 0 });
        }

        if capturing {
            if !is_dummy(vk) {
                out.capture = Some((vk, down, false));
            }
            return out;
        }

        if !down {
            if self.talk_trigger_vk.load(Ordering::Relaxed) == vk {
                self.talk_trigger_vk.store(0, Ordering::Relaxed);
            }
            if packed_contains(talk, vk) && self.talk_active.swap(false, Ordering::Relaxed) {
                self.raw_owned_talk.store(false, Ordering::Relaxed);
                out.push_event(Key::TalkUp);
            }
            return out;
        }
        if was_down {
            self.sync_stale_down(&self.raw_down, vk, talk, now, env.typeless_shared, &mut env.async_down, &mut out);
            return out;
        }

        self.sync_stale_down(&self.raw_down, vk, talk, now, env.typeless_shared, &mut env.async_down, &mut out);
        if vk == VK_ENTER {
            out.enter_at = Some(now as u32);
        }
        if vk == VK_ESC && env.busy {
            if now.saturating_sub(self.last_esc_fire_ms.load(Ordering::Relaxed)) >= 150 {
                self.last_esc_fire_ms.store(now, Ordering::Relaxed);
                out.push_event(Key::Esc);
            }
            return out;
        }
        if self.talk_active.load(Ordering::Relaxed)
            && !packed_contains(talk, vk)
            && !self.talk_other.swap(true, Ordering::Relaxed)
        {
            out.push_event(Key::TalkAbort);
        }
        if packed_complete(talk, vk, &self.raw_down) && !self.talk_active.load(Ordering::Relaxed) {
            if !talk_debounced(self.last_talk_fire_ms.load(Ordering::Relaxed), now) {
                self.last_talk_fire_ms.store(now, Ordering::Relaxed);
                self.talk_active.store(true, Ordering::Relaxed);
                self.talk_other.store(false, Ordering::Relaxed);
                self.raw_owned_talk.store(true, Ordering::Relaxed);
                if env.typeless_shared {
                    self.talk_trigger_vk.store(vk, Ordering::Relaxed);
                } else if packed_has_alt(talk) {
                    out.suppress_alt = true;
                }
                out.push_event(Key::TalkDown);
            }
        } else if packed_complete(paste, vk, &self.raw_down) {
            if now.saturating_sub(self.last_paste_fire_ms.load(Ordering::Relaxed)) >= 150 {
                self.last_paste_fire_ms.store(now, Ordering::Relaxed);
                if packed_has_alt(paste) {
                    out.suppress_alt = true;
                }
                out.push_event(Key::PasteLast);
            }
        }
        out
    }

    fn process_wm_hotkey<F, G>(&self, id: i32, now: u64, env: Env<F, G>) -> Decision
    where
        F: FnMut(u32) -> bool,
        G: FnMut(u64, bool, usize) -> bool,
    {
        let mut out = Decision::default();
        if self.capturing.load(Ordering::Relaxed) {
            return out;
        }
        match id {
            HOTKEY_ID_TALK => {
                if now.saturating_sub(self.last_talk_fire_ms.load(Ordering::Relaxed)) < 200 {
                    return out;
                }
                let talk = self.talk.load(Ordering::Relaxed);
                if !side_modifiers_compatible(talk, env.async_down) {
                    return out;
                }
                self.last_talk_fire_ms.store(now, Ordering::Relaxed);
                self.talk_active.store(true, Ordering::Relaxed);
                self.talk_other.store(false, Ordering::Relaxed);
                if packed_has_alt(talk) {
                    out.suppress_alt = true;
                }
                out.push_event(Key::TalkDown);
                out.poll_wm_hotkey_release = Some(talk);
            }
            HOTKEY_ID_PASTE => {
                if now.saturating_sub(self.last_paste_fire_ms.load(Ordering::Relaxed)) < 200 {
                    return out;
                }
                let paste = self.paste.load(Ordering::Relaxed);
                if !side_modifiers_compatible(paste, env.async_down) {
                    return out;
                }
                self.last_paste_fire_ms.store(now, Ordering::Relaxed);
                if packed_has_alt(paste) {
                    out.suppress_alt = true;
                }
                out.push_event(Key::PasteLast);
            }
            _ => {}
        }
        out
    }
}

#[cfg(test)]
#[path = "hotkey_tests.rs"]
mod tests;
