//! 纯函数调度策略与确定性状态机（时间与网络 I/O 均可注入测试）。

use super::{
    ActivationMode, ActivationOutcome, FiveHourWindowKind, FiveHourWindowState,
    ModelActivationSettings, VendorRuntimeSnapshot,
};
use crate::providers::ProviderAllowance;
use jiff::Timestamp;
use jiff::tz::TimeZone;
use std::collections::HashMap;
use std::time::Duration;

/// 自动激活模式下，当重置时刻未知时的兜底巡检间隔。
pub(crate) const AUTO_POLL_INTERVAL_MS: u64 = 5 * 60 * 1000;
/// 已知 `reset_at` 到期后的缓冲时间，规避客户端与服务端时钟轻微偏差。
pub(crate) const RESET_BUFFER_MS: u64 = 60 * 1000;
/// 单厂商成功激活后的冷却期，防止服务端额度缓存延迟触发重复激活。
pub(crate) const SUCCESS_COOLDOWN_MS: u64 = 20 * 60 * 1000;
/// 单厂商激活失败后的退避期，避免短时间内高频重打失败接口。
pub(crate) const FAILURE_BACKOFF_MS: u64 = 5 * 60 * 1000;
/// 定时整点的宽限触发窗（5 分钟）：防止休眠或线程调度延迟漏过整点，
/// 同时避免用户在非整点刚开启定时模式时误补发很久之前的旧整点。
pub(crate) const SCHEDULED_GRACE_MS: u64 = 5 * 60 * 1000;
/// 默认最大休眠周期，确保系统休眠唤醒后仍能较快恢复评估。
const MAX_WAIT_MS: u64 = 60 * 1000;

/// 抽象的外部额度查询与激活发送端口，便于生产实现与单元测试解耦。
pub(crate) trait ActivationPort {
    fn query_allowance(&self, target_id: &str, force: bool) -> ProviderAllowance;
    fn send_activation(&self, target_id: &str) -> Result<(), String>;
}

/// 本地时钟下的整点槽位信息。
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct ScheduledSlot {
    pub slot_key: String,
    pub slot_start_ms: u64,
    pub next_slot_ms: u64,
}

#[derive(Clone, Debug, Default)]
struct VendorState {
    known_reset_at_ms: Option<u64>,
    cooldown_until_ms: u64,
    next_poll_at_ms: u64,
    last_scheduled_slot: Option<String>,
    snapshot: VendorRuntimeSnapshot,
}

/// 主机级五小时限额激活调度状态机。
#[derive(Default)]
pub(crate) struct ActivationEngine {
    vendors: HashMap<String, VendorState>,
}

impl ActivationEngine {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    pub(crate) fn snapshot(&self, target_id: &str) -> Option<VendorRuntimeSnapshot> {
        self.vendors
            .get(target_id)
            .map(|entry| entry.snapshot.clone())
    }

    /// 清除不再属于当前设置或切回关闭状态时的调度游标（保留最近历史快照供展示）。
    pub(crate) fn reconcile_settings(&mut self, settings: &ModelActivationSettings) {
        if settings.mode == ActivationMode::Off {
            for state in self.vendors.values_mut() {
                state.next_poll_at_ms = 0;
            }
        }
    }

    /// 执行一次全目标评估，并返回建议的下一次休眠时长。
    pub(crate) fn tick(
        &mut self,
        settings: &ModelActivationSettings,
        now_ms: u64,
        tz: &TimeZone,
        port: &dyn ActivationPort,
    ) -> Duration {
        if settings.mode == ActivationMode::Off || settings.vendors.is_empty() {
            return Duration::from_secs(60 * 60);
        }
        let mut next_wake_ms = now_ms.saturating_add(MAX_WAIT_MS);
        for target_id in &settings.vendors {
            let candidate = match settings.mode {
                ActivationMode::Off => next_wake_ms,
                ActivationMode::Auto => self.tick_auto(target_id, now_ms, port),
                ActivationMode::Scheduled => {
                    self.tick_scheduled(target_id, settings.interval_hours, now_ms, tz, port)
                }
            };
            next_wake_ms = next_wake_ms.min(candidate);
        }
        let delta = next_wake_ms
            .saturating_sub(now_ms)
            .clamp(1_000, MAX_WAIT_MS);
        Duration::from_millis(delta)
    }

    fn tick_auto(&mut self, target_id: &str, now_ms: u64, port: &dyn ActivationPort) -> u64 {
        let state = self.vendors.entry(target_id.to_owned()).or_default();
        if now_ms < state.cooldown_until_ms {
            return state.cooldown_until_ms;
        }
        if let Some(reset_at) = state.known_reset_at_ms {
            let check_at = reset_at.saturating_add(RESET_BUFFER_MS);
            if now_ms < check_at {
                return check_at;
            }
        }
        if now_ms < state.next_poll_at_ms {
            return state.next_poll_at_ms;
        }
        let allowance = port.query_allowance(target_id, true);
        let window = classify_five_hour_window(&allowance, now_ms);
        state.snapshot.last_checked_at = Some(now_ms);
        state.snapshot.state = window.kind();
        state.snapshot.reset_at = window.reset_at_ms();
        match window {
            FiveHourWindowState::Active { reset_at_ms } => {
                state.known_reset_at_ms = reset_at_ms;
                state.next_poll_at_ms = reset_at_ms
                    .map(|ts| ts.saturating_add(RESET_BUFFER_MS))
                    .unwrap_or_else(|| now_ms.saturating_add(AUTO_POLL_INTERVAL_MS));
                state.next_poll_at_ms
            }
            FiveHourWindowState::Idle => {
                state.known_reset_at_ms = None;
                execute_activation(state, target_id, now_ms, port);
                state.cooldown_until_ms
            }
            FiveHourWindowState::NeedsAuth | FiveHourWindowState::Unknown => {
                state.known_reset_at_ms = None;
                state.next_poll_at_ms = now_ms.saturating_add(AUTO_POLL_INTERVAL_MS);
                state.next_poll_at_ms
            }
        }
    }

    fn tick_scheduled(
        &mut self,
        target_id: &str,
        interval_hours: u8,
        now_ms: u64,
        tz: &TimeZone,
        port: &dyn ActivationPort,
    ) -> u64 {
        let Some(slot) = scheduled_slot_at(now_ms, interval_hours, tz) else {
            return now_ms.saturating_add(MAX_WAIT_MS);
        };
        let state = self.vendors.entry(target_id.to_owned()).or_default();
        let in_grace = now_ms >= slot.slot_start_ms
            && now_ms < slot.slot_start_ms.saturating_add(SCHEDULED_GRACE_MS);
        if !in_grace || state.last_scheduled_slot.as_deref() == Some(slot.slot_key.as_str()) {
            return slot.next_slot_ms.saturating_add(1_000);
        }
        state.last_scheduled_slot = Some(slot.slot_key);
        if now_ms < state.cooldown_until_ms {
            state.snapshot.last_checked_at = Some(now_ms);
            state.snapshot.last_outcome = Some(ActivationOutcome::SkippedActive);
            return slot.next_slot_ms.saturating_add(1_000);
        }
        let allowance = port.query_allowance(target_id, false);
        let window = classify_five_hour_window(&allowance, now_ms);
        state.snapshot.last_checked_at = Some(now_ms);
        state.snapshot.state = window.kind();
        state.snapshot.reset_at = window.reset_at_ms();
        if let FiveHourWindowState::Active { reset_at_ms } = window {
            state.known_reset_at_ms = reset_at_ms;
            state.snapshot.last_outcome = Some(ActivationOutcome::SkippedActive);
        } else {
            state.known_reset_at_ms = None;
            execute_activation(state, target_id, now_ms, port);
        }
        slot.next_slot_ms.saturating_add(1_000)
    }
}

fn execute_activation(
    state: &mut VendorState,
    target_id: &str,
    now_ms: u64,
    port: &dyn ActivationPort,
) {
    match port.send_activation(target_id) {
        Ok(()) => {
            state.cooldown_until_ms = now_ms.saturating_add(SUCCESS_COOLDOWN_MS);
            state.next_poll_at_ms = state.cooldown_until_ms;
            state.snapshot.last_activated_at = Some(now_ms);
            state.snapshot.last_outcome = Some(ActivationOutcome::Activated);
            state.snapshot.state = FiveHourWindowKind::Active;
        }
        Err(_) => {
            state.cooldown_until_ms = now_ms.saturating_add(FAILURE_BACKOFF_MS);
            state.next_poll_at_ms = state.cooldown_until_ms;
            state.snapshot.last_outcome = Some(ActivationOutcome::Failed);
        }
    }
}

/// 根据厂商额度快照判定五小时窗口当前是活跃倒计时中、已空闲待激活，还是无法判定。
pub(crate) fn classify_five_hour_window(
    allowance: &ProviderAllowance,
    now_ms: u64,
) -> FiveHourWindowState {
    if allowance.status == "needs_auth" {
        return FiveHourWindowState::NeedsAuth;
    }
    if allowance.status != "available" {
        return FiveHourWindowState::Unknown;
    }
    let Some(item) = allowance.items.iter().find(|item| {
        item.kind == "quota" && item.unit.as_deref() == Some("%") && item.window_hours == Some(5)
    }) else {
        return FiveHourWindowState::Unknown;
    };
    if let Some(reset_at) = item.reset_at {
        if reset_at > now_ms {
            return FiveHourWindowState::Active {
                reset_at_ms: Some(reset_at),
            };
        }
        return FiveHourWindowState::Idle;
    }
    let remaining = item.value.parse::<f64>().ok().filter(|v| v.is_finite());
    match remaining {
        Some(pct) if pct < 100.0 => FiveHourWindowState::Active { reset_at_ms: None },
        Some(_) => FiveHourWindowState::Idle,
        None => FiveHourWindowState::Unknown,
    }
}

/// 计算本地时区下从 00:00 起按 `interval_hours`（1/2/3/4）对齐的当前与下一整点槽位。
pub(crate) fn scheduled_slot_at(
    now_ms: u64,
    interval_hours: u8,
    tz: &TimeZone,
) -> Option<ScheduledSlot> {
    if !super::ALLOWED_INTERVAL_HOURS.contains(&interval_hours) {
        return None;
    }
    let ts = Timestamp::from_millisecond(i64::try_from(now_ms).ok()?).ok()?;
    let local = ts.to_zoned(tz.clone());
    let interval = i8::try_from(interval_hours).ok()?;
    let slot_hour = (local.hour() / interval) * interval;
    let slot_date = local.date();
    let slot_dt = slot_date.at(slot_hour, 0, 0, 0);
    let slot_zdt = tz.to_ambiguous_zoned(slot_dt).compatible().ok()?;
    let (next_date, next_hour) = if slot_hour + interval < 24 {
        (slot_date, slot_hour + interval)
    } else {
        (slot_date.tomorrow().ok()?, 0)
    };
    let next_zdt = tz
        .to_ambiguous_zoned(next_date.at(next_hour, 0, 0, 0))
        .compatible()
        .ok()?;
    let slot_start_ms = u64::try_from(slot_zdt.timestamp().as_millisecond()).ok()?;
    let next_slot_ms = u64::try_from(next_zdt.timestamp().as_millisecond()).ok()?;
    let slot_key = format!(
        "{:04}-{:02}-{:02}T{:02}",
        slot_date.year(),
        slot_date.month(),
        slot_date.day(),
        slot_hour
    );
    Some(ScheduledSlot {
        slot_key,
        slot_start_ms,
        next_slot_ms,
    })
}
