//! 识别/整理收尾阶段的纯状态机：决定何时转云端识别、何时放弃整理改用识别原话。
//! 不开线程、不读时钟、不联网、不碰界面，桌面端与安卓端共用。

use std::time::Duration;

/// 启动云端识别的原因。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reason {
    /// 本地识别超过 `patience` 仍未完成。
    Slow,
    /// 本地识别失败（或长口述补认后仍有缺段）。
    Failed,
}

impl Reason {
    pub const fn as_str(self) -> &'static str {
        match self {
            Reason::Slow => "slow",
            Reason::Failed => "failed",
        }
    }
}

/// 驱动状态机的输入事件。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Event {
    /// 时间到达某个点（配合 `elapsed` 传入自松手以来的时长）。
    Tick,
    /// 本地识别已完成，开始进入云端整理。
    AsrReady,
    /// 本地完整结果已就绪。
    LocalDone,
    /// 本地识别失败；`has_partial` 表示仍保有部分已认出的本地文字。
    LocalFailed { has_partial: bool },
    /// 云端识别已返回；`non_empty` 表示认出了有效文字。
    CloudDone { non_empty: bool },
    /// 用户取消。
    Cancel,
}

/// 状态机给出的下一步动作。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    /// 继续等待。
    Wait,
    /// 启动云端识别（同一会话最多触发一次）。
    StartCloud { reason: Reason, after_ms: u64 },
    /// 识别早已完成、整理超过 `patience + grace`，放弃整理直接交付识别原话（不发录音）。
    GiveUpPolish,
    /// 采用本地结果。
    UseLocal,
    /// 采用云端结果。
    UseCloud { reason: Reason, after_ms: u64 },
    /// 本地与云端都不可用：有部分本地文字则交付部分文字，否则按失败处理。
    DeliverPartialOrFail { deliver_partial: bool },
    /// 本次流程已取消。
    Cancelled,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CloudState {
    Idle,
    Running { reason: Reason, after_ms: u64 },
    Failed,
}

/// 云端兜底与整理超时的纯判定器。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Handoff {
    pub patience: Duration,
    pub grace: Duration,
    asr_ready: bool,
    cloud: CloudState,
    local_failed: Option<bool>,
    done: bool,
}

impl Handoff {
    pub const fn new(patience: Duration, grace: Duration) -> Self {
        Self {
            patience,
            grace,
            asr_ready: false,
            cloud: CloudState::Idle,
            local_failed: None,
            done: false,
        }
    }

    /// 下一个需要唤醒并送入 `Event::Tick` 的时刻（距松手时长）；`None` 表示不再需要定时唤醒。
    pub fn next_deadline(&self) -> Option<Duration> {
        if self.done {
            return None;
        }
        match self.cloud {
            CloudState::Idle => {
                if self.asr_ready {
                    Some(self.patience + self.grace)
                } else {
                    Some(self.patience)
                }
            }
            // 云端一旦启动（无论在途还是失败），不再重复启动也不再触发放弃整理。
            CloudState::Running { .. } | CloudState::Failed => None,
        }
    }

    pub fn cloud_running(&self) -> bool {
        matches!(self.cloud, CloudState::Running { .. })
    }

    pub fn on(&mut self, event: Event, elapsed: Duration) -> Action {
        if matches!(event, Event::Cancel) {
            self.done = true;
            return Action::Cancelled;
        }
        if self.done {
            return Action::Wait;
        }
        match event {
            Event::Cancel => unreachable!(),
            Event::AsrReady => {
                self.asr_ready = true;
                Action::Wait
            }
            Event::Tick => match self.cloud {
                CloudState::Idle => {
                    if !self.asr_ready && elapsed >= self.patience {
                        let after_ms = elapsed.as_millis() as u64;
                        self.cloud = CloudState::Running { reason: Reason::Slow, after_ms };
                        Action::StartCloud { reason: Reason::Slow, after_ms }
                    } else if self.asr_ready && elapsed >= self.patience + self.grace {
                        self.done = true;
                        Action::GiveUpPolish
                    } else {
                        Action::Wait
                    }
                }
                CloudState::Running { .. } | CloudState::Failed => Action::Wait,
            },
            Event::LocalDone => {
                self.done = true;
                Action::UseLocal
            }
            Event::LocalFailed { has_partial } => {
                self.local_failed = Some(has_partial);
                match self.cloud {
                    CloudState::Idle => {
                        let after_ms = elapsed.as_millis() as u64;
                        self.cloud = CloudState::Running { reason: Reason::Failed, after_ms };
                        Action::StartCloud { reason: Reason::Failed, after_ms }
                    }
                    CloudState::Running { .. } => Action::Wait,
                    CloudState::Failed => {
                        self.done = true;
                        Action::DeliverPartialOrFail { deliver_partial: has_partial }
                    }
                }
            }
            Event::CloudDone { non_empty } => match self.cloud {
                CloudState::Running { reason, after_ms } => {
                    if non_empty {
                        self.done = true;
                        Action::UseCloud { reason, after_ms }
                    } else {
                        self.cloud = CloudState::Failed;
                        if let Some(has_partial) = self.local_failed {
                            self.done = true;
                            Action::DeliverPartialOrFail { deliver_partial: has_partial }
                        } else {
                            Action::Wait
                        }
                    }
                }
                CloudState::Idle | CloudState::Failed => Action::Wait,
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    #[test]
    fn slow_asr_starts_cloud_at_patience_and_races_local_vs_cloud() {
        let mut h = Handoff::new(ms(1800), ms(900));
        assert_eq!(h.next_deadline(), Some(ms(1800)));
        assert_eq!(h.on(Event::Tick, ms(1799)), Action::Wait);
        assert_eq!(
            h.on(Event::Tick, ms(1800)),
            Action::StartCloud { reason: Reason::Slow, after_ms: 1800 }
        );
        // 云端已启动：不再重复启动，也不再设超时触发放弃整理。
        assert_eq!(h.next_deadline(), None);
        assert_eq!(h.on(Event::AsrReady, ms(2000)), Action::Wait);
        assert_eq!(h.next_deadline(), None);
        assert_eq!(h.on(Event::Tick, ms(5000)), Action::Wait);

        // 谁先到用谁：云端先到 -> UseCloud
        let mut h_cloud = h;
        assert_eq!(
            h_cloud.on(Event::CloudDone { non_empty: true }, ms(2200)),
            Action::UseCloud { reason: Reason::Slow, after_ms: 1800 }
        );

        // 本地先到 -> UseLocal
        let mut h_local = h;
        assert_eq!(h_local.on(Event::LocalDone, ms(2100)), Action::UseLocal);
    }

    #[test]
    fn slow_polish_gives_up_at_patience_plus_grace_without_cloud() {
        let mut h = Handoff::new(ms(1800), ms(900));
        assert_eq!(h.on(Event::AsrReady, ms(600)), Action::Wait);
        assert_eq!(h.next_deadline(), Some(ms(2700)));
        // 到 patience 不发云端，继续等 grace。
        assert_eq!(h.on(Event::Tick, ms(1800)), Action::Wait);
        assert_eq!(h.on(Event::Tick, ms(2699)), Action::Wait);
        assert_eq!(h.on(Event::Tick, ms(2700)), Action::GiveUpPolish);
        assert_eq!(h.next_deadline(), None);
    }

    #[test]
    fn polish_finishing_within_grace_uses_local() {
        let mut h = Handoff::new(ms(1800), ms(900));
        assert_eq!(h.on(Event::AsrReady, ms(1500)), Action::Wait);
        assert_eq!(h.on(Event::Tick, ms(1800)), Action::Wait);
        assert_eq!(h.on(Event::LocalDone, ms(2500)), Action::UseLocal);
    }

    #[test]
    fn local_failure_immediately_starts_cloud_and_respects_partial_on_cloud_failure() {
        let mut h = Handoff::new(ms(1800), ms(900));
        assert_eq!(
            h.on(Event::LocalFailed { has_partial: true }, ms(300)),
            Action::StartCloud { reason: Reason::Failed, after_ms: 300 }
        );
        assert_eq!(h.next_deadline(), None);

        // 云端成功 -> UseCloud(Failed)
        let mut ok = h;
        assert_eq!(
            ok.on(Event::CloudDone { non_empty: true }, ms(700)),
            Action::UseCloud { reason: Reason::Failed, after_ms: 300 }
        );

        // 云端失败或返回空 -> 有部分文字则交付部分文字
        let mut bad = h;
        assert_eq!(
            bad.on(Event::CloudDone { non_empty: false }, ms(700)),
            Action::DeliverPartialOrFail { deliver_partial: true }
        );

        // 无部分文字 -> 报失败
        let mut no_partial = Handoff::new(ms(1800), ms(900));
        assert_eq!(
            no_partial.on(Event::LocalFailed { has_partial: false }, ms(200)),
            Action::StartCloud { reason: Reason::Failed, after_ms: 200 }
        );
        assert_eq!(
            no_partial.on(Event::CloudDone { non_empty: false }, ms(500)),
            Action::DeliverPartialOrFail { deliver_partial: false }
        );
    }

    #[test]
    fn cloud_failure_keeps_waiting_for_local_until_local_finishes_or_fails() {
        let mut h = Handoff::new(ms(1000), ms(500));
        assert_eq!(
            h.on(Event::Tick, ms(1000)),
            Action::StartCloud { reason: Reason::Slow, after_ms: 1000 }
        );
        // 云端失败后继续等本地，不重启云端也不放弃整理。
        assert_eq!(h.on(Event::CloudDone { non_empty: false }, ms(1200)), Action::Wait);
        assert_eq!(h.next_deadline(), None);
        assert_eq!(h.on(Event::Tick, ms(4000)), Action::Wait);

        // 本地最终成功 -> UseLocal
        let mut local_ok = h;
        assert_eq!(local_ok.on(Event::LocalDone, ms(2500)), Action::UseLocal);

        // 本地最终也失败（有部分文字）-> 交付部分文字，不重发云端
        let mut local_partial = h;
        assert_eq!(
            local_partial.on(Event::LocalFailed { has_partial: true }, ms(2500)),
            Action::DeliverPartialOrFail { deliver_partial: true }
        );

        // 本地最终也失败（无部分文字）-> 报错
        let mut local_err = h;
        assert_eq!(
            local_err.on(Event::LocalFailed { has_partial: false }, ms(2500)),
            Action::DeliverPartialOrFail { deliver_partial: false }
        );
    }

    #[test]
    fn local_failure_while_slow_cloud_in_flight_waits_for_cloud() {
        let mut h = Handoff::new(ms(1000), ms(500));
        assert_eq!(
            h.on(Event::Tick, ms(1000)),
            Action::StartCloud { reason: Reason::Slow, after_ms: 1000 }
        );
        // 本地随后失败，不重复启动云端，继续等在途云端结果。
        assert_eq!(h.on(Event::LocalFailed { has_partial: true }, ms(1300)), Action::Wait);
        let mut ok = h;
        assert_eq!(
            ok.on(Event::CloudDone { non_empty: true }, ms(1600)),
            Action::UseCloud { reason: Reason::Slow, after_ms: 1000 }
        );
        let mut bad = h;
        assert_eq!(
            bad.on(Event::CloudDone { non_empty: false }, ms(1600)),
            Action::DeliverPartialOrFail { deliver_partial: true }
        );
    }

    #[test]
    fn cancel_overrides_everything_and_blocks_future_cloud_start() {
        let mut h = Handoff::new(ms(1000), ms(500));
        assert_eq!(h.on(Event::Cancel, ms(100)), Action::Cancelled);
        assert_eq!(h.next_deadline(), None);
        assert_eq!(h.on(Event::Tick, ms(2000)), Action::Wait);
        assert_eq!(h.on(Event::LocalFailed { has_partial: false }, ms(2100)), Action::Wait);
        assert_eq!(h.on(Event::CloudDone { non_empty: true }, ms(2200)), Action::Wait);
    }
}
