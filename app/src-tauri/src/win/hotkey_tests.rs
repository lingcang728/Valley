use super::*;

fn is_typeless_tag(extra: usize) -> bool {
    (extra & 0xFFFF) == 0x4C45
}

fn env<'a>(
    busy: bool,
    typeless_shared: bool,
    held: &'a [u32],
) -> Env<impl FnMut(u32) -> bool + 'a, impl FnMut(u64, bool, usize) -> bool> {
    Env {
        busy,
        typeless_shared,
        is_typeless_paste_tag: is_typeless_tag,
        async_down: move |vk| held.contains(&vk),
        swallow_typeless_paste: |_, _, _| false,
    }
}

fn ll(vk: u32, down: bool, now_ms: u64) -> KeyInput {
    KeyInput { source: Source::LowLevel { injected: false, extra_info: 0 }, vk, down, now_ms }
}

fn ll_inj(vk: u32, down: bool, now_ms: u64, extra_info: usize) -> KeyInput {
    KeyInput { source: Source::LowLevel { injected: true, extra_info }, vk, down, now_ms }
}

fn raw(vk: u32, down: bool, now_ms: u64) -> KeyInput {
    KeyInput { source: Source::RawInput { device_present: true }, vk, down, now_ms }
}

fn events(d: Decision) -> Vec<Key> {
    d.events.into_iter().flatten().collect()
}

#[test]
fn hold_to_talk_and_release() {
    let st = HotkeyState::new();
    st.set_bindings(&[VK_RMENU_U32], &[VK_LCONTROL_U32, VK_RSHIFT_U32, VK_V.0 as u32]);

    let d1 = st.process(ll(VK_RMENU_U32, true, 1000), env(false, false, &[VK_RMENU_U32]));
    assert_eq!(events(d1), [Key::TalkDown]);
    assert!(d1.suppress_alt);
    assert!(!d1.swallow);

    let d2 = st.process(ll(VK_RMENU_U32, false, 1600), env(false, false, &[]));
    assert_eq!(events(d2), [Key::TalkUp]);
    assert!(!d2.swallow);
}

#[test]
fn left_ctrl_plus_left_alt_chord_and_side_specificity() {
    let st = HotkeyState::new();
    st.set_bindings(&[VK_LCONTROL_U32, VK_LMENU_U32], &[]);

    // 右 Ctrl + 左 Alt 不触发。
    assert_eq!(events(st.process(ll(VK_RCONTROL_U32, true, 1000), env(false, false, &[VK_RCONTROL_U32]))), []);
    assert_eq!(
        events(st.process(ll(VK_LMENU_U32, true, 1010), env(false, false, &[VK_RCONTROL_U32, VK_LMENU_U32]))),
        []
    );
    st.process(ll(VK_LMENU_U32, false, 1050), env(false, false, &[VK_RCONTROL_U32]));
    st.process(ll(VK_RCONTROL_U32, false, 1060), env(false, false, &[]));

    // 左 Ctrl + 左 Alt 触发，松开任一键结束。
    assert_eq!(events(st.process(ll(VK_LCONTROL_U32, true, 2000), env(false, false, &[VK_LCONTROL_U32]))), []);
    let fire = st.process(
        ll(VK_LMENU_U32, true, 2010),
        env(false, false, &[VK_LCONTROL_U32, VK_LMENU_U32]),
    );
    assert_eq!(events(fire), [Key::TalkDown]);
    assert!(fire.suppress_alt);
    assert_eq!(events(st.process(ll(VK_LCONTROL_U32, false, 2400), env(false, false, &[VK_LMENU_U32]))), [Key::TalkUp]);
    assert_eq!(events(st.process(ll(VK_LMENU_U32, false, 2420), env(false, false, &[]))), []);
}

#[test]
fn debounce_blocks_retrigger_within_150ms_and_allows_after() {
    let st = HotkeyState::new();
    st.set_bindings(&[VK_LMENU_U32, b'Q' as u32], &[]);

    st.process(ll(VK_LMENU_U32, true, 1000), env(false, false, &[VK_LMENU_U32]));
    let d1 = st.process(ll(b'Q' as u32, true, 1010), env(false, false, &[VK_LMENU_U32, b'Q' as u32]));
    assert_eq!(events(d1), [Key::TalkDown]);
    assert!(d1.swallow);
    let u1 = st.process(ll(b'Q' as u32, false, 1050), env(false, false, &[VK_LMENU_U32]));
    assert_eq!(events(u1), [Key::TalkUp]);
    assert!(u1.swallow);

    // 150ms 内再次按下 Q：被去抖挡下，且非协同下仍吞掉 Q 避免落到前台。
    let bounce = st.process(ll(b'Q' as u32, true, 1120), env(false, false, &[VK_LMENU_U32, b'Q' as u32]));
    assert_eq!(events(bounce), []);
    assert!(bounce.swallow);
    let bounce_up = st.process(ll(b'Q' as u32, false, 1140), env(false, false, &[VK_LMENU_U32]));
    assert_eq!(events(bounce_up), []);
    assert!(bounce_up.swallow);

    // 满 150ms 后正常触发。
    let d2 = st.process(ll(b'Q' as u32, true, 1160), env(false, false, &[VK_LMENU_U32, b'Q' as u32]));
    assert_eq!(events(d2), [Key::TalkDown]);
    assert!(d2.swallow);
}

#[test]
fn key_auto_repeat_while_holding_does_not_retrigger_or_abort() {
    let st = HotkeyState::new();
    st.set_bindings(&[VK_LMENU_U32, b'Q' as u32], &[]);

    st.process(ll(VK_LMENU_U32, true, 1000), env(false, false, &[VK_LMENU_U32]));
    let d1 = st.process(ll(b'Q' as u32, true, 1010), env(false, false, &[VK_LMENU_U32, b'Q' as u32]));
    assert_eq!(events(d1), [Key::TalkDown]);
    assert!(d1.swallow);

    // 长按自动重复：不重复发 TalkDown、不发 TalkAbort，且继续吞掉 Q。
    for t in [1300, 1340, 1380] {
        let rep = st.process(ll(b'Q' as u32, true, t), env(false, false, &[VK_LMENU_U32, b'Q' as u32]));
        assert_eq!(events(rep), []);
        assert!(rep.swallow);
    }
    assert_eq!(events(st.process(ll(b'Q' as u32, false, 1500), env(false, false, &[VK_LMENU_U32]))), [Key::TalkUp]);
}

#[test]
fn same_key_seen_by_hook_and_raw_input_fires_only_once() {
    let st = HotkeyState::new();
    st.set_bindings(&[VK_LCONTROL_U32, VK_LMENU_U32], &[]);

    // 钩子与 Raw Input 先后看到同一次 LCtrl+LAlt 按下和抬起。
    assert_eq!(events(st.process(ll(VK_LCONTROL_U32, true, 1000), env(false, false, &[VK_LCONTROL_U32]))), []);
    assert_eq!(events(st.process(raw(VK_LCONTROL_U32, true, 1002), env(false, false, &[VK_LCONTROL_U32]))), []);

    assert_eq!(
        events(st.process(ll(VK_LMENU_U32, true, 1010), env(false, false, &[VK_LCONTROL_U32, VK_LMENU_U32]))),
        [Key::TalkDown]
    );
    let raw_dup = st.process(raw(VK_LMENU_U32, true, 1012), env(false, false, &[VK_LCONTROL_U32, VK_LMENU_U32]));
    assert_eq!(events(raw_dup), []);
    assert_eq!(raw_dup.heal_ll_hook, None);

    assert_eq!(events(st.process(ll(VK_LMENU_U32, false, 1600), env(false, false, &[VK_LCONTROL_U32]))), [Key::TalkUp]);
    assert_eq!(events(st.process(raw(VK_LMENU_U32, false, 1602), env(false, false, &[VK_LCONTROL_U32]))), []);
}

#[test]
fn typeless_swallows_trigger_key_and_raw_input_takes_over_through_release() {
    let st = HotkeyState::new();
    st.set_bindings(&[VK_LCONTROL_U32, VK_LMENU_U32], &[]);

    // LCtrl 正常经过钩子与 Raw Input。
    st.process(ll(VK_LCONTROL_U32, true, 1000), env(false, true, &[VK_LCONTROL_U32]));
    st.process(raw(VK_LCONTROL_U32, true, 1002), env(false, true, &[VK_LCONTROL_U32]));

    // LAlt 被上游 Typeless 2.17 吞掉：钩子没见过 LAlt，只有 Raw Input 收到，且 GetAsyncKeyState(LAlt)==0。
    let down = st.process(raw(VK_LMENU_U32, true, 1015), env(false, true, &[VK_LCONTROL_U32]));
    assert_eq!(events(down), [Key::TalkDown]);
    assert_eq!(down.heal_ll_hook, Some(VK_LMENU_U32));
    // 即使随即自愈同步，LAlt 在 RAW_DOWN 中仍按着，不得提前发 TalkUp。
    assert_eq!(st.sync_after_ll_heal(VK_LMENU_U32, 1015, true, |vk| vk == VK_LCONTROL_U32), None);

    // 按住期间 LCtrl 自动重复且 GetAsyncKeyState(LAlt)==0，保护机制避免误判 LAlt 已松开。
    let rep = st.process(ll(VK_LCONTROL_U32, true, 1400), env(false, true, &[VK_LCONTROL_U32]));
    assert_eq!(events(rep), []);

    // 松开 LAlt 时同样被 Typeless 吞掉：Raw Input 接住对应的 TalkUp。
    let up = st.process(raw(VK_LMENU_U32, false, 1800), env(false, true, &[VK_LCONTROL_U32]));
    assert_eq!(events(up), [Key::TalkUp]);
    assert!(!st.is_talk_active());
}

#[test]
fn mixed_physical_and_injected_keys_do_not_trigger_but_pure_macro_does() {
    let st = HotkeyState::new();
    st.set_bindings(&[VK_LCONTROL_U32, VK_LMENU_U32], &[]);

    // 1) 物理 LAlt + 外部注入 LCtrl（非 Typeless 签名）混拼不触发。
    st.process(ll(VK_LMENU_U32, true, 1000), env(false, false, &[VK_LMENU_U32]));
    let mixed = st.process(
        ll_inj(VK_LCONTROL_U32, true, 1010, 0x1234),
        env(false, false, &[VK_LMENU_U32, VK_LCONTROL_U32]),
    );
    assert_eq!(events(mixed), []);
    st.process(ll_inj(VK_LCONTROL_U32, false, 1020, 0x1234), env(false, false, &[VK_LMENU_U32]));
    st.process(ll(VK_LMENU_U32, false, 1030), env(false, false, &[]));

    // 2) 带 Typeless 粘贴签名（0x4C45）的注入 LCtrl 直接忽略，不进 DOWN。
    st.process(ll_inj(VK_LCONTROL_U32, true, 2000, 0x4C45), env(false, true, &[VK_LCONTROL_U32]));
    assert!(!st.down_bit(VK_LCONTROL_U32));
    let with_alt = st.process(ll(VK_LMENU_U32, true, 2010), env(false, true, &[VK_LCONTROL_U32, VK_LMENU_U32]));
    assert_eq!(events(with_alt), []);
    st.process(ll(VK_LMENU_U32, false, 2020), env(false, true, &[]));

    // 3) 鼠标宏全注入 LCtrl + LAlt 正常触发。
    st.process(ll_inj(VK_LCONTROL_U32, true, 3000, 0x484B), env(false, false, &[VK_LCONTROL_U32]));
    let macro_fire = st.process(
        ll_inj(VK_LMENU_U32, true, 3005, 0x484B),
        env(false, false, &[VK_LCONTROL_U32, VK_LMENU_U32]),
    );
    assert_eq!(events(macro_fire), [Key::TalkDown]);
}

#[test]
fn other_key_during_talk_triggers_talk_abort_once() {
    let st = HotkeyState::new();
    st.set_bindings(&[VK_LCONTROL_U32, VK_LMENU_U32], &[]);

    st.process(ll(VK_LCONTROL_U32, true, 1000), env(false, false, &[VK_LCONTROL_U32]));
    assert_eq!(
        events(st.process(ll(VK_LMENU_U32, true, 1010), env(false, false, &[VK_LCONTROL_U32, VK_LMENU_U32]))),
        [Key::TalkDown]
    );
    // 说话期间按 A -> 触发一次 TalkAbort；再按 B 不重复发。
    assert_eq!(
        events(st.process(ll(b'A' as u32, true, 1050), env(false, false, &[VK_LCONTROL_U32, VK_LMENU_U32, b'A' as u32]))),
        [Key::TalkAbort]
    );
    assert_eq!(
        events(st.process(ll(b'B' as u32, true, 1080), env(false, false, &[VK_LCONTROL_U32, VK_LMENU_U32, b'B' as u32]))),
        []
    );
    assert_eq!(events(st.process(ll(VK_LMENU_U32, false, 1120), env(false, false, &[VK_LCONTROL_U32]))), [Key::TalkUp]);
}

#[test]
fn missed_key_up_recovers_via_stale_sync() {
    let st = HotkeyState::new();
    st.set_bindings(&[VK_LCONTROL_U32, VK_LMENU_U32], &[]);

    // 1) LShift 漏掉抬起（例如切到管理员窗口），后续物理上已松开 -> 再按 LCtrl+LAlt 自动清掉残留并触发。
    st.process(ll(VK_LSHIFT_U32, true, 1000), env(false, false, &[VK_LSHIFT_U32]));
    st.process(ll(VK_LCONTROL_U32, true, 2000), env(false, false, &[VK_LCONTROL_U32]));
    assert!(!st.down_bit(VK_LSHIFT_U32));
    let fire = st.process(
        ll(VK_LMENU_U32, true, 2010),
        env(false, false, &[VK_LCONTROL_U32, VK_LMENU_U32]),
    );
    assert_eq!(events(fire), [Key::TalkDown]);

    // 2) TALK_ACTIVE 期间 LCtrl 与 LAlt 均漏掉抬起 -> 下一次按其他键立刻同步发出 TalkUp 解除卡死。
    let recover = st.process(ll(b'K' as u32, true, 3000), env(false, false, &[b'K' as u32]));
    assert_eq!(events(recover), [Key::TalkUp]);
    assert!(!st.is_talk_active());
}

#[test]
fn esc_when_busy_fires_once_and_is_swallowed() {
    let st = HotkeyState::new();
    st.set_bindings(&[VK_LCONTROL_U32, VK_LMENU_U32], &[]);

    // 空闲时 Esc 不触发、不吞键。
    let idle = st.process(ll(VK_ESC, true, 1000), env(false, false, &[VK_ESC]));
    assert_eq!(events(idle), []);
    assert!(!idle.swallow);
    st.process(ll(VK_ESC, false, 1020), env(false, false, &[]));

    // 忙碌时 Esc 触发一次并吞掉（含自动重复、150ms 内连按、抬起）。
    let d1 = st.process(ll(VK_ESC, true, 2000), env(true, false, &[VK_ESC]));
    assert_eq!(events(d1), [Key::Esc]);
    assert!(d1.swallow);
    let rep = st.process(ll(VK_ESC, true, 2030), env(true, false, &[VK_ESC]));
    assert_eq!(events(rep), []);
    assert!(rep.swallow);
    let u1 = st.process(ll(VK_ESC, false, 2060), env(true, false, &[]));
    assert_eq!(events(u1), []);
    assert!(u1.swallow);
    let fast = st.process(ll(VK_ESC, true, 2100), env(true, false, &[VK_ESC]));
    assert_eq!(events(fast), []);
    assert!(fast.swallow);
}

#[test]
fn own_injected_keys_never_loop_back() {
    let st = HotkeyState::new();
    st.set_bindings(&[VK_LCONTROL_U32, VK_LMENU_U32], &[]);

    // LL 钩子带 OURS 标记：跳过不进 DOWN、不触发、不吞键。
    let d1 = st.process(ll_inj(VK_LCONTROL_U32, true, 1000, OURS), env(false, false, &[VK_LCONTROL_U32]));
    let d2 = st.process(ll_inj(VK_LMENU_U32, true, 1005, OURS), env(false, false, &[VK_LCONTROL_U32, VK_LMENU_U32]));
    assert_eq!(events(d1), []);
    assert_eq!(events(d2), []);
    assert!(!d1.swallow && !d2.swallow);
    assert!(st.is_idle_keys());

    // Raw Input 无设备句柄且在 OURS_UNTIL_MS 窗口内：跳过不回环。
    st.mark_ours_until(2200);
    let r1 = st.process(
        KeyInput { source: Source::RawInput { device_present: false }, vk: VK_LCONTROL_U32, down: true, now_ms: 2050 },
        env(false, false, &[VK_LCONTROL_U32]),
    );
    let r2 = st.process(
        KeyInput { source: Source::RawInput { device_present: false }, vk: VK_LMENU_U32, down: true, now_ms: 2060 },
        env(false, false, &[VK_LCONTROL_U32, VK_LMENU_U32]),
    );
    assert_eq!(events(r1), []);
    assert_eq!(events(r2), []);
    assert!(!st.raw_down_bit(VK_LCONTROL_U32) && !st.raw_down_bit(VK_LMENU_U32));
}

#[test]
fn wm_hotkey_checks_side_modifiers_and_deduplicates_with_hook() {
    let st = HotkeyState::new();
    st.set_bindings(&[VK_LMENU_U32, b'Q' as u32], &[]);

    // 右 Alt 按下但绑定的是左 Alt -> 拒绝。
    let wrong = st.process(
        KeyInput { source: Source::WmHotkey { id: HOTKEY_ID_TALK }, vk: 0, down: true, now_ms: 1000 },
        env(false, false, &[VK_RMENU_U32, b'Q' as u32]),
    );
    assert_eq!(events(wrong), []);

    // 左 Alt 按下 -> 触发 TalkDown 并要求启动松键轮询。
    let ok = st.process(
        KeyInput { source: Source::WmHotkey { id: HOTKEY_ID_TALK }, vk: 0, down: true, now_ms: 1000 },
        env(false, false, &[VK_LMENU_U32, b'Q' as u32]),
    );
    assert_eq!(events(ok), [Key::TalkDown]);
    assert_eq!(ok.poll_wm_hotkey_release, Some(pack(&[VK_LMENU_U32, b'Q' as u32])));

    // 200ms 内重复 WM_HOTKEY 被去重。
    let dup = st.process(
        KeyInput { source: Source::WmHotkey { id: HOTKEY_ID_TALK }, vk: 0, down: true, now_ms: 1150 },
        env(false, false, &[VK_LMENU_U32, b'Q' as u32]),
    );
    assert_eq!(events(dup), []);
}

#[test]
fn packed_hotkey_helpers() {
    let p = pack(&[VK_LMENU_U32, b'Q' as u32]);
    assert_eq!(packed_len(p), 2);
    assert!(packed_contains(p, VK_LMENU_U32));
    assert!(packed_contains(p, b'Q' as u32));
    assert!(!packed_contains(p, VK_RMENU_U32));
    assert!(packed_has_alt(p));
    let reg = packed_to_reg_hotkey(p);
    assert_eq!(reg, Some((MOD_ALT | MOD_NOREPEAT, b'Q' as u32)));

    let mod_only = pack(&[VK_LCONTROL_U32, VK_LMENU_U32]);
    assert_eq!(packed_to_reg_hotkey(mod_only), None);
    assert!(packed_has_alt(mod_only));
}

#[test]
fn non_chord_keys_never_block_hotkeys_unless_bound() {
    let talk = pack(&[VK_LCONTROL_U32, VK_LMENU_U32]);
    let paste = pack(&[VK_LCONTROL_U32, VK_RSHIFT_U32, VK_V.0 as u32]);
    for vk in [
        0xB1u32, 0xB0, 0xB3, 0xAE, 0xAF, 0xA6, 0xFC, 0xE8, 0xFF, 0xE5, 0xE7, 0x2C, 0x13,
        0x10, 0x11, 0x12, 0x7C, 0x86,
    ] {
        assert!(!track_key(vk, talk, paste), "should ignore vk {vk:#X}");
    }
    for vk in [VK_LCONTROL_U32, VK_LMENU_U32, VK_LSHIFT_U32, b'A' as u32, VK_ESC, VK_ENTER, 0x70, 0x7B, 0x14, 0x2E] {
        assert!(track_key(vk, talk, paste), "should track vk {vk:#X}");
    }
    for vk in [0xB1u32, 0x7C, 0x11] {
        assert!(track_key(vk, pack(&[vk]), paste), "bound vk {vk:#X} should be tracked");
    }
    let st = HotkeyState::new();
    st.set_bindings(&[VK_LCONTROL_U32, VK_LMENU_U32], &[VK_LCONTROL_U32, VK_RSHIFT_U32, VK_V.0 as u32]);
    st.process(ll(0xB1, true, 1000), env(false, false, &[0xB1]));
    st.process(ll(VK_LCONTROL_U32, true, 1010), env(false, false, &[0xB1, VK_LCONTROL_U32]));
    assert_eq!(
        events(st.process(ll(VK_LMENU_U32, true, 1020), env(false, false, &[0xB1, VK_LCONTROL_U32, VK_LMENU_U32]))),
        [Key::TalkDown]
    );
}

#[test]
fn hook_seen_and_typeless_swallow_guards_work() {
    assert!(!hook_saw_event_at(0, 10));
    assert!(hook_saw_event_at(100, 100));
    assert!(hook_saw_event_at(100, 180));
    assert!(!hook_saw_event_at(100, 181));
    assert!(hook_saw_event_at(u32::MAX - 10, (u32::MAX as u64) + 25));
    assert!(!hook_saw_event_at(u32::MAX - 10, (u32::MAX as u64) + 95));

    assert!(may_be_swallowed_downstream(VK_LMENU_U32, true, VK_LMENU_U32, true, 1000, 1001));
    assert!(may_be_swallowed_downstream(VK_LMENU_U32, true, VK_LMENU_U32, true, 1000, 20_000));
    assert!(!may_be_swallowed_downstream(VK_LCONTROL_U32, true, VK_LMENU_U32, true, 1000, 1001));
    assert!(!may_be_swallowed_downstream(VK_LMENU_U32, false, VK_LMENU_U32, true, 1000, 1001));
    assert!(may_be_swallowed_downstream(VK_LMENU_U32, true, VK_LMENU_U32, false, 1000, 3999));
    assert!(!may_be_swallowed_downstream(VK_LMENU_U32, true, VK_LMENU_U32, false, 1000, 4000));
}

#[test]
fn talk_debounce_and_heal_preserve_active_hold() {
    assert!(!talk_debounced(0, 50));
    assert!(talk_debounced(1_000, 1_080));
    assert!(talk_debounced(1_000, 1_149));
    assert!(!talk_debounced(1_000, 1_150));

    let talk = pack(&[VK_LCONTROL_U32, VK_LMENU_U32]);
    let raw_bits = [const { AtomicU64::new(0) }; 4];
    set_bit(&raw_bits, VK_LCONTROL_U32, true);
    set_bit(&raw_bits, VK_LMENU_U32, true);
    assert!(!should_release_talk_on_heal(talk, &raw_bits));
    set_bit(&raw_bits, VK_LMENU_U32, false);
    assert!(should_release_talk_on_heal(talk, &raw_bits));
}
