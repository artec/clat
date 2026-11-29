//! 五小时限额「模型激活」域：配置模型、厂商目录、调度策略与后台执行器。

pub(crate) mod catalog;
pub(crate) mod policy;
pub(crate) mod runtime;
#[cfg(test)]
mod tests;

use serde::{Deserialize, Serialize};
use std::collections::HashSet;

/// 激活请求发送的极简提示词，用于点亮五小时限额窗口倒计时。
pub(crate) const ACTIVATION_PROMPT: &str = "测试，无需回复";

/// 定时激活允许的整点间隔（小时），均从本地时钟 00:00 起算。
pub(crate) const ALLOWED_INTERVAL_HOURS: [u8; 4] = [1, 2, 3, 4];

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActivationMode {
    #[default]
    Off,
    Auto,
    Scheduled,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ModelActivationSettings {
    pub mode: ActivationMode,
    /// 定时激活模式的整点间隔小时数（仅允许 1 / 2 / 3 / 4，默认 1）。
    #[serde(default = "default_interval_hours")]
    pub interval_hours: u8,
    /// 已启用激活的五小时限额厂商目标 ID 列表（按序去重）。
    #[serde(default)]
    pub vendors: Vec<String>,
}

impl Default for ModelActivationSettings {
    fn default() -> Self {
        Self {
            mode: ActivationMode::Off,
            interval_hours: default_interval_hours(),
            vendors: Vec::new(),
        }
    }
}

impl ModelActivationSettings {
    pub(crate) fn is_default(&self) -> bool {
        self == &Self::default()
    }

    /// 规范化并校验配置；拒绝非法间隔、未知厂商 ID 或重复厂商 ID。
    pub(crate) fn validate(
        &self,
        known_vendor_ids: &HashSet<String>,
    ) -> Result<Self, ActivationConfigError> {
        if !ALLOWED_INTERVAL_HOURS.contains(&self.interval_hours) {
            return Err(ActivationConfigError::InvalidInterval);
        }
        let mut seen = HashSet::new();
        let mut vendors = Vec::with_capacity(self.vendors.len());
        for id in &self.vendors {
            if !known_vendor_ids.contains(id) || !seen.insert(id.clone()) {
                return Err(ActivationConfigError::InvalidVendors);
            }
            vendors.push(id.clone());
        }
        if self.mode != ActivationMode::Off && vendors.is_empty() {
            return Err(ActivationConfigError::EmptyVendors);
        }
        Ok(Self {
            mode: self.mode,
            interval_hours: self.interval_hours,
            vendors,
        })
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ActivationConfigError {
    InvalidInterval,
    InvalidVendors,
    EmptyVendors,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum FiveHourWindowKind {
    Active,
    Idle,
    NeedsAuth,
    #[default]
    Unknown,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum FiveHourWindowState {
    Active { reset_at_ms: Option<u64> },
    Idle,
    NeedsAuth,
    Unknown,
}

impl FiveHourWindowState {
    pub(crate) fn kind(self) -> FiveHourWindowKind {
        match self {
            Self::Active { .. } => FiveHourWindowKind::Active,
            Self::Idle => FiveHourWindowKind::Idle,
            Self::NeedsAuth => FiveHourWindowKind::NeedsAuth,
            Self::Unknown => FiveHourWindowKind::Unknown,
        }
    }

    pub(crate) fn reset_at_ms(self) -> Option<u64> {
        match self {
            Self::Active { reset_at_ms } => reset_at_ms,
            Self::Idle | Self::NeedsAuth | Self::Unknown => None,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ActivationOutcome {
    Activated,
    SkippedActive,
    Failed,
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize)]
pub(crate) struct VendorRuntimeSnapshot {
    pub state: FiveHourWindowKind,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reset_at: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_activated_at: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_checked_at: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_outcome: Option<ActivationOutcome>,
}

fn default_interval_hours() -> u8 {
    1
}
