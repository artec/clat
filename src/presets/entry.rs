use super::{ModelConfig, ModelPreset, preset_by_id};
use crate::model::{ModelVendor, endpoint_vendor};
use serde::{Deserialize, Serialize};

/// MiniMax M Plan 双入口（2026-12-03）：GLM Coding Plan bigmodel/zai
/// 同款——同一份预设表、两个官方 OpenAI 兼容入口各自发 Key（国内
/// api.minimax.cn/v1、国际 api.minimax.io/v1，模型 id 完全相同）。
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum MiniMaxPlanEntry {
    #[default]
    Cn,
    Io,
}

impl MiniMaxPlanEntry {
    const ALL: [Self; 2] = [Self::Cn, Self::Io];

    pub(crate) const fn endpoint(self) -> &'static str {
        match self {
            Self::Cn => "https://api.minimax.cn/v1",
            Self::Io => "https://api.minimax.io/v1",
        }
    }

    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::Cn => "cn",
            Self::Io => "io",
        }
    }

    pub(crate) const fn origin(self) -> &'static str {
        match self {
            Self::Cn => "https://api.minimax.cn",
            Self::Io => "https://api.minimax.io",
        }
    }

    pub(crate) fn from_endpoint(endpoint: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|entry| entry.endpoint() == endpoint)
    }

    pub(crate) fn from_preset_config(config: &ModelConfig) -> Option<Self> {
        let preset = preset_by_id(config.preset.as_deref()?)?;
        Self::from_endpoint(preset.endpoint)?;
        if preset.model != config.model
            || preset.protocol != config.protocol
            || preset.request_path != config.request_path
        {
            return None;
        }
        Self::from_endpoint(&config.endpoint)
    }

    /// Only the two official gateways mint a slot; lookalike domains and
    /// credential-bearing URLs stay slotless（GLM 同款 fail-closed 判据）.
    pub(crate) fn from_gateway(endpoint: &str) -> Option<Self> {
        let url = url::Url::parse(endpoint).ok()?;
        if !url.username().is_empty() || url.password().is_some() {
            return None;
        }
        let origin = url.origin().ascii_serialization();
        Self::ALL.into_iter().find(|entry| entry.origin() == origin)
    }
}

/// VA Coding/Agent Plan 双入口（2026-12-05 负责人令）：同一份预设表、
/// 同一 ark 网关域名下的两个订阅端点——Coding Plan
/// `ark.cn-beijing.volces.com/api/coding/v3` 与 Agent Plan
/// `ark.cn-beijing.volces.com/api/plan/v3`（官方 agent-plan
/// 其他工具页）。两套餐**各自发专属 API Key**（官方明示不通用），语言
/// 模型 id 完全同表（Agent Plan 另含视频/生图/语音模态，CLAT 范围外）。
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum VaPlanEntry {
    #[default]
    Coding,
    Agent,
}

impl VaPlanEntry {
    const ALL: [Self; 2] = [Self::Coding, Self::Agent];

    pub(crate) const fn endpoint(self) -> &'static str {
        match self {
            Self::Coding => "https://ark.cn-beijing.volces.com/api/coding/v3",
            Self::Agent => "https://ark.cn-beijing.volces.com/api/plan/v3",
        }
    }

    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::Coding => "coding",
            Self::Agent => "agent",
        }
    }

    pub(crate) fn from_endpoint(endpoint: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|entry| entry.endpoint() == endpoint)
    }

    pub(crate) fn from_preset_config(config: &ModelConfig) -> Option<Self> {
        let preset = preset_by_id(config.preset.as_deref()?)?;
        Self::from_endpoint(preset.endpoint)?;
        if preset.model != config.model
            || preset.protocol != config.protocol
            || preset.request_path != config.request_path
        {
            return None;
        }
        Self::from_endpoint(&config.endpoint)
    }

    /// 两入口同源（ark.<region>.volces.com），与 GLM/MiniMax 的按源分辨
    /// 不同——这里按**路径前缀**分辨（/api/coding 与 /api/plan）。只认
    /// 两个官方路径；按量 `/api/v3` 等其它路径返回 None（回到厂商
    /// 默认槽，见 `vendor_credential_slot`）。
    pub(crate) fn from_gateway(endpoint: &str) -> Option<Self> {
        let url = url::Url::parse(endpoint).ok()?;
        if !url.username().is_empty() || url.password().is_some() {
            return None;
        }
        let origin = url::Url::parse(Self::Coding.endpoint())
            .ok()?
            .origin()
            .ascii_serialization();
        if url.origin().ascii_serialization() != origin {
            return None;
        }
        let path = url.path();
        if path.starts_with("/api/coding") {
            Some(Self::Coding)
        } else if path.starts_with("/api/plan") {
            Some(Self::Agent)
        } else {
            None
        }
    }
}

pub const QWEN_TOKEN_PLAN_ALIYUN_ENDPOINT: &str =
    "https://token-plan.ap-southeast-1.maas.aliyuncs.com/compatible-mode/v1";
pub const QWEN_TOKEN_PLAN_QIANWEN_ENDPOINT: &str =
    "https://token-plan.maas.qianwenaiapi.com/compatible-mode/v1";

pub fn qwen_token_plan_entry(endpoint: &str) -> Option<&'static str> {
    match endpoint {
        QWEN_TOKEN_PLAN_ALIYUN_ENDPOINT => Some("aliyun"),
        QWEN_TOKEN_PLAN_QIANWEN_ENDPOINT => Some("qianwen"),
        _ => None,
    }
}

pub(crate) fn qwen_entry_endpoint(entry: &str) -> Option<&'static str> {
    match entry {
        "aliyun" => Some(QWEN_TOKEN_PLAN_ALIYUN_ENDPOINT),
        "qianwen" => Some(QWEN_TOKEN_PLAN_QIANWEN_ENDPOINT),
        _ => None,
    }
}

/// Qwen shares a key slot. Its platform-specific prefix restores the entry
/// after switching away, with Aliyun as the fallback for unfamiliar keys.
pub fn qwen_entry_for_key(key: &str) -> &'static str {
    if key.trim_start().starts_with("sk-sp-") {
        "qianwen"
    } else {
        "aliyun"
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum GlmCodingEntry {
    #[default]
    BigModel,
    Zai,
}

impl GlmCodingEntry {
    const ALL: [Self; 2] = [Self::BigModel, Self::Zai];

    pub(crate) const fn endpoint(self) -> &'static str {
        match self {
            Self::BigModel => "https://open.bigmodel.cn/api/coding/paas/v4",
            Self::Zai => "https://api.z.ai/api/coding/paas/v4",
        }
    }

    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::BigModel => "bigmodel",
            Self::Zai => "zai",
        }
    }

    pub(crate) const fn origin(self) -> &'static str {
        match self {
            Self::BigModel => "https://open.bigmodel.cn",
            Self::Zai => "https://api.z.ai",
        }
    }

    pub(crate) fn from_endpoint(endpoint: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|entry| entry.endpoint() == endpoint)
    }

    pub(crate) fn from_preset_config(config: &ModelConfig) -> Option<Self> {
        let preset = preset_by_id(config.preset.as_deref()?)?;
        Self::from_endpoint(preset.endpoint)?;
        if preset.model != config.model
            || preset.protocol != config.protocol
            || preset.request_path != config.request_path
        {
            return None;
        }
        Self::from_endpoint(&config.endpoint)
    }

    pub(crate) fn from_gateway(endpoint: &str) -> Option<Self> {
        let url = url::Url::parse(endpoint).ok()?;
        if !url.username().is_empty() || url.password().is_some() {
            return None;
        }
        let origin = url.origin().ascii_serialization();
        Self::ALL.into_iter().find(|entry| entry.origin() == origin)
    }
}

pub(crate) fn vendor_credential_slot(endpoint: &str) -> Option<&'static str> {
    let vendor = endpoint_vendor(endpoint);
    if vendor == ModelVendor::Glm {
        return match GlmCodingEntry::from_gateway(endpoint)? {
            // Keep the domestic built-ins' saved slot from earlier versions.
            GlmCodingEntry::BigModel => vendor.storage_key(),
            GlmCodingEntry::Zai => Some("GlmZai"),
        };
    }
    if vendor == ModelVendor::MiniMax {
        // MiniMax M Plan 双入口各自发 Key（GLM 同款分槽）。
        return match MiniMaxPlanEntry::from_gateway(endpoint)? {
            MiniMaxPlanEntry::Cn => Some("MiniMax"),
            MiniMaxPlanEntry::Io => Some("MiniMaxIo"),
        };
    }
    if vendor == ModelVendor::Volcengine {
        // VA Coding/Agent Plan 各自发专属 Key（2026-12-05）：Coding 沿用
        // 厂商默认槽（存量不迁移）；按量 /api/v3 等未识别路径回落默认槽。
        return match VaPlanEntry::from_gateway(endpoint) {
            Some(VaPlanEntry::Coding) => Some("Volcengine"),
            Some(VaPlanEntry::Agent) => Some("VolcengineAgent"),
            None => vendor.storage_key(),
        };
    }
    vendor.storage_key()
}

pub(crate) fn preset_entry_endpoint(preset: &ModelPreset, entry: &str) -> Option<&'static str> {
    if qwen_token_plan_entry(preset.endpoint).is_some() {
        return qwen_entry_endpoint(entry);
    }
    if MiniMaxPlanEntry::from_endpoint(preset.endpoint).is_some() {
        return MiniMaxPlanEntry::ALL
            .into_iter()
            .find(|candidate| candidate.as_str() == entry)
            .map(MiniMaxPlanEntry::endpoint);
    }
    if VaPlanEntry::from_endpoint(preset.endpoint).is_some() {
        return VaPlanEntry::ALL
            .into_iter()
            .find(|candidate| candidate.as_str() == entry)
            .map(VaPlanEntry::endpoint);
    }
    GlmCodingEntry::from_endpoint(preset.endpoint)?;
    GlmCodingEntry::ALL
        .into_iter()
        .find(|candidate| candidate.as_str() == entry)
        .map(GlmCodingEntry::endpoint)
}

pub fn preset_accepts_endpoint(preset: &ModelPreset, endpoint: &str) -> bool {
    preset.endpoint == endpoint
        || (qwen_token_plan_entry(preset.endpoint).is_some()
            && qwen_token_plan_entry(endpoint).is_some())
        || (GlmCodingEntry::from_endpoint(preset.endpoint).is_some()
            && GlmCodingEntry::from_endpoint(endpoint).is_some())
        || (MiniMaxPlanEntry::from_endpoint(preset.endpoint).is_some()
            && MiniMaxPlanEntry::from_endpoint(endpoint).is_some())
        || (VaPlanEntry::from_endpoint(preset.endpoint).is_some()
            && VaPlanEntry::from_endpoint(endpoint).is_some())
}

#[cfg(test)]
#[test]
fn glm_entry_credential_slots_require_the_official_gateway() {
    assert_eq!(
        vendor_credential_slot("https://open.bigmodel.cn/api/anthropic"),
        Some("Glm")
    );
    assert_eq!(
        vendor_credential_slot("https://api.z.ai/api/anthropic"),
        Some("GlmZai")
    );
    assert_eq!(
        vendor_credential_slot("https://api.z.ai.example.com/api/anthropic"),
        None
    );
    assert_eq!(
        vendor_credential_slot("https://login@api.z.ai/api/anthropic"),
        None
    );
    assert_eq!(
        vendor_credential_slot("http://api.z.ai/api/anthropic"),
        None
    );
}

/// MiniMax 双入口分槽（2026-12-03）：国内/国际各自 Key 槽，只有两个
/// 官方网关铸槽；相似域名与带凭据 URL fail-closed 无槽（GLM 同款）。
#[cfg(test)]
#[test]
fn minimax_entry_credential_slots_require_the_official_gateway() {
    assert_eq!(
        vendor_credential_slot("https://api.minimax.cn/v1"),
        Some("MiniMax")
    );
    assert_eq!(
        vendor_credential_slot("https://api.minimax.io/v1"),
        Some("MiniMaxIo")
    );
    // 相似域名不铸槽（含官方文档平台域名 minimaxi.com——非 API 入口）。
    assert_eq!(
        vendor_credential_slot("https://api.minimax.io.example.com/v1"),
        None
    );
    assert_eq!(
        vendor_credential_slot("https://platform.minimaxi.com/v1"),
        None
    );
    assert_eq!(
        vendor_credential_slot("https://user@api.minimax.io/v1"),
        None
    );
    assert_eq!(vendor_credential_slot("http://api.minimax.io/v1"), None);
}

/// VA 双入口分槽（2026-12-05）：同源不同路径——按 /api/coding 与
/// /api/plan 前缀分辨；按量 /api/v3 等未识别路径回落厂商默认槽
///（存量按量配置不丢 Key 记忆），相似域名 fail-closed 无槽。
#[cfg(test)]
#[test]
fn va_entry_credential_slots_split_by_gateway_path() {
    assert_eq!(
        vendor_credential_slot("https://ark.cn-beijing.volces.com/api/coding/v3"),
        Some("Volcengine")
    );
    assert_eq!(
        vendor_credential_slot("https://ark.cn-beijing.volces.com/api/plan/v3"),
        Some("VolcengineAgent")
    );
    // Anthropic 腿（/api/plan、/api/coding 无 /v3）同入口同槽。
    assert_eq!(
        vendor_credential_slot("https://ark.cn-beijing.volces.com/api/plan"),
        Some("VolcengineAgent")
    );
    // 按量端点沿用厂商默认槽（VA 双入口接入前的行为不变）。
    assert_eq!(
        vendor_credential_slot("https://ark.cn-beijing.volces.com/api/v3"),
        Some("Volcengine")
    );
    assert_eq!(
        vendor_credential_slot("https://ark.cn-beijing.volces.example.com/api/plan/v3"),
        None
    );
}
