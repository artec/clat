//! 设置族文件（MP-1 §3/§4.1）：`settings.json`（模型状态 + 档案 +
//! 活动指针，结构原样平移——B9 刚审计闭环，本轮只换载体）、
//! `credentials.json`（厂商 key 记忆，0600，替代 `vendor:` 伪档案行）、
//! `trust.json`（项目信任门，CLAT 特色）。均为**事实类**：撕裂进抢救
//! 路径、版本错位 fail-closed（json_file 纪律）。

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::Path;

use super::json_file::{self, Loaded, UnitTag};
use crate::presets::{GlmCodingEntry, MiniMaxPlanEntry, VaPlanEntry};

pub(crate) const SETTINGS_NAME: &str = "settings.json";
pub(crate) const SETTINGS_UNIT: (&str, u64) = ("settings", 1);
pub(crate) const CREDENTIALS_NAME: &str = "credentials.json";
pub(crate) const CREDENTIALS_UNIT: (&str, u64) = ("credentials", 1);
pub(crate) const TRUST_NAME: &str = "trust.json";
pub(crate) const TRUST_UNIT: (&str, u64) = ("trust", 1);

/// `settings.json`：单槽活动态 + 命名档案（原 model_state +
/// model_profiles 两表的 JSON 平移；config/runtime 内嵌为真 JSON 对象
/// 而非 SQLite 时代的转义字符串）。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct SettingsFile {
    pub unit: UnitTag,
    #[serde(
        default,
        rename = "modelState",
        skip_serializing_if = "Option::is_none"
    )]
    pub model_state: Option<ModelStateRow>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub profiles: BTreeMap<String, ProfileRow>,
    #[serde(default, skip_serializing_if = "UtilitySettingsRow::is_default")]
    pub utility: UtilitySettingsRow,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub goal_handoff: Option<crate::goal::HandoffSettings>,
    /// 主机级五小时限额模型激活策略（自动/定时整点）。
    #[serde(
        default,
        rename = "modelActivation",
        skip_serializing_if = "crate::activation::ModelActivationSettings::is_default"
    )]
    pub model_activation: crate::activation::ModelActivationSettings,
    /// Kimi Coding Plan account tier. Independent of the currently selected
    /// model; missing legacy settings default conservatively to Plus.
    #[serde(default, rename = "kimiTier")]
    pub kimi_tier: KimiTier,
    /// Hy Token Plan 套餐（2026-11-28）：Hy（混元，缺省 = 存量视图
    /// 不变）或 Common（通用聚合，名单见 presets/hy_plan.rs）。
    #[serde(default, rename = "hyTier")]
    pub hy_tier: HyTier,
    #[serde(default, rename = "glmEntry")]
    pub glm_entry: GlmCodingEntry,
    /// MiniMax M Plan 入口（2026-12-03）：国内 cn（缺省，存量视图
    /// 不变）或国际 io（GLM 同款持久化厂商偏好）。
    #[serde(default, rename = "minimaxEntry")]
    pub minimax_entry: MiniMaxPlanEntry,
    /// VA Coding/Agent Plan 入口（2026-12-05）：coding（缺省，存量
    /// 视图不变）或 agent——同一份预设表、两个订阅端点各自发 Key。
    #[serde(default, rename = "vaEntry")]
    pub va_entry: VaPlanEntry,
}

impl SettingsFile {
    pub(crate) fn empty() -> Self {
        Self {
            unit: UnitTag::new(SETTINGS_UNIT.0, SETTINGS_UNIT.1),
            model_state: None,
            profiles: BTreeMap::new(),
            utility: UtilitySettingsRow::default(),
            goal_handoff: None,
            model_activation: crate::activation::ModelActivationSettings::default(),
            kimi_tier: KimiTier::default(),
            hy_tier: HyTier::default(),
            glm_entry: GlmCodingEntry::default(),
            minimax_entry: MiniMaxPlanEntry::default(),
            va_entry: VaPlanEntry::default(),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum KimiTier {
    #[default]
    Plus,
    Pro,
}

impl KimiTier {
    pub(crate) fn parse(value: &str) -> Option<Self> {
        match value {
            "plus" => Some(Self::Plus),
            "pro" => Some(Self::Pro),
            _ => None,
        }
    }

    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Plus => "plus",
            Self::Pro => "pro",
        }
    }

    pub(crate) fn context_window(self) -> u32 {
        match self {
            Self::Plus => 262_144,
            Self::Pro => 1_048_576,
        }
    }
}

/// Hy Token Plan 订阅套餐（2026-11-28 负责人令；同日二次令：通用为
/// 缺省档）：官方"两个独立套餐"——Hy（混元系）与通用 Common（多厂
/// 商聚合）。两套餐共用同一 API Key 与端点
/// （tokenhub.tencentmaas.com/plan/v3，官方个人版概览），区别在
/// 选择面上的模型名单：Common 名单含 Hy 系全部与第三方八模型，Hy
/// 仅混元系。缺省 Common = 无设置用户默认看到通用全名单（设置页
/// 单选通用在前）。
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum HyTier {
    #[default]
    Common,
    Hy,
}

impl HyTier {
    pub(crate) fn parse(value: &str) -> Option<Self> {
        match value {
            "hy" => Some(Self::Hy),
            "common" => Some(Self::Common),
            _ => None,
        }
    }

    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Hy => "hy",
            Self::Common => "common",
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct UtilitySettingsRow {
    #[serde(rename = "namingEnabled")]
    pub naming_enabled: bool,
    #[serde(
        rename = "summaryEnabled",
        default = "session_summary_default",
        skip_serializing_if = "is_true"
    )]
    pub summary_enabled: bool,
    #[serde(rename = "suggestionsEnabled")]
    pub suggestions_enabled: bool,
    #[serde(default = "automatic_followups_default")]
    pub automatic_followups: bool,
    #[serde(
        rename = "steerReceptionEnabled",
        default = "steer_reception_default",
        skip_serializing_if = "is_true"
    )]
    pub steer_reception_enabled: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
}

impl UtilitySettingsRow {
    fn is_default(&self) -> bool {
        self == &Self::default()
    }
}

fn session_summary_default() -> bool {
    true
}

fn steer_reception_default() -> bool {
    true
}

fn is_true(value: &bool) -> bool {
    *value
}

fn is_false(value: &bool) -> bool {
    !*value
}

impl Default for UtilitySettingsRow {
    fn default() -> Self {
        Self {
            naming_enabled: true,
            summary_enabled: session_summary_default(),
            suggestions_enabled: false,
            automatic_followups: true,
            steer_reception_enabled: steer_reception_default(),
            profile: None,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct ModelStateRow {
    pub config: serde_json::Value,
    pub runtime: serde_json::Value,
    #[serde(
        default,
        rename = "activeProfile",
        skip_serializing_if = "Option::is_none"
    )]
    pub active_profile: Option<String>,
    #[serde(rename = "updatedAt")]
    pub updated_at: String,
}

/// 同一自定义厂商下单个模型的独立参数配置（与厂商连接/凭据解耦）。
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct ProfileModelSettings {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_family: Option<crate::ModelFamily>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_context_tokens: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_limit: Option<u32>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub custom_thinking: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thinking_level: Option<crate::ThinkingLevel>,
}

impl ProfileModelSettings {
    /// 从当前配置提取模型级参数快照（用于同步回写当前模型条目）。
    pub(crate) fn from_config(config: &crate::ModelConfig) -> Self {
        let normalized = config.clone().normalized();
        let levels = crate::config_thinking_levels(&normalized);
        let level = crate::effective_thinking_level(&normalized);
        let thinking_enabled = !levels.is_empty() && level.is_some();
        Self {
            model_family: normalized.model_family,
            max_context_tokens: normalized.max_context_tokens,
            output_limit: normalized.output_limit,
            custom_thinking: normalized.custom_thinking || thinking_enabled,
            thinking_level: if thinking_enabled { level } else { None },
        }
    }

    /// 将单个模型的专属参数投影到厂商基础 `ModelConfig`，保留端点、密钥、隐藏头体与花费预算。
    pub(crate) fn apply_to(&self, config: &mut crate::ModelConfig, model_id: &str) {
        config.preset = None;
        config.migrate_legacy_overrides();
        config.model = model_id.to_owned();
        config.model_family = self.model_family;
        config.max_context_tokens = self.max_context_tokens;
        config.overrides.max_context_tokens = self
            .max_context_tokens
            .map_or(crate::Override::Clear, crate::Override::Set);
        config.output_limit = self.output_limit;
        config.overrides.output_limit = self
            .output_limit
            .map_or(crate::Override::Clear, crate::Override::Set);
        // 切换模型前清理上个模型由 CLAT 注入的思考字段，防止跨系列参数串味。
        crate::clear_injected_thinking(&mut config.extra_body, true);
        if self.custom_thinking {
            config.custom_thinking = true;
            let chosen = self
                .thinking_level
                .or_else(|| crate::config_thinking_levels(config).last().copied())
                .unwrap_or(crate::ThinkingLevel::Max);
            config.overrides.thinking_level = crate::Override::Set(chosen);
        } else {
            config.custom_thinking = false;
            config.overrides.thinking_level = crate::Override::Clear;
        }
        config.apply_overrides();
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct ProfileRow {
    pub config: serde_json::Value,
    pub runtime: serde_json::Value,
    /// 同一自定义厂商下可切换的模型 ID。空表示只有 config.model 一个。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub models: Vec<String>,
    /// 逐模型独立参数映射（key = model ID）；旧配置缺省为空。
    #[serde(
        default,
        rename = "modelSettings",
        skip_serializing_if = "BTreeMap::is_empty"
    )]
    pub model_settings: BTreeMap<String, ProfileModelSettings>,
    #[serde(rename = "createdAt")]
    pub created_at: String,
    #[serde(rename = "updatedAt")]
    pub updated_at: String,
}

/// `credentials.json`：厂商 key 记忆库（INV-VK1..3 的载体从
/// `model_profiles` 的 `vendor:` 保留行迁出为物理独立文件；用户档案
/// 命名仍拒绝 `vendor:` 前缀——纵深防御，语义不变）。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct CredentialsFile {
    pub unit: UnitTag,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub vendors: BTreeMap<String, VendorRow>,
}

impl CredentialsFile {
    pub(crate) fn empty() -> Self {
        Self {
            unit: UnitTag::new(CREDENTIALS_UNIT.0, CREDENTIALS_UNIT.1),
            vendors: BTreeMap::new(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct VendorRow {
    pub runtime: serde_json::Value,
    #[serde(rename = "updatedAt")]
    pub updated_at: String,
}

/// `trust.json`：canonical 路径 → 信任时间。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct TrustFile {
    pub unit: UnitTag,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub projects: BTreeMap<String, TrustRow>,
}

impl TrustFile {
    pub(crate) fn empty() -> Self {
        Self {
            unit: UnitTag::new(TRUST_UNIT.0, TRUST_UNIT.1),
            projects: BTreeMap::new(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct TrustRow {
    #[serde(rename = "trustedAt")]
    pub trusted_at: String,
}

/// 一次设置族加载的结果：文件态 + 抢救诊断（撕裂残件已改名保留）。
pub(crate) struct LoadedSettings {
    pub settings: SettingsFile,
    pub credentials: CredentialsFile,
    pub trust: TrustFile,
    pub diagnostics: Vec<String>,
}

pub(crate) fn load(
    root_dir: &cap_std::fs::Dir,
    root: &Path,
) -> Result<LoadedSettings, super::ControlError> {
    let mut diagnostics = Vec::new();
    let settings = load_one(
        json_file::load::<SettingsFile>(root_dir, root, SETTINGS_NAME, SETTINGS_UNIT),
        SettingsFile::empty,
        SETTINGS_NAME,
        &mut diagnostics,
    )?;
    let credentials = load_one(
        json_file::load::<CredentialsFile>(root_dir, root, CREDENTIALS_NAME, CREDENTIALS_UNIT),
        CredentialsFile::empty,
        CREDENTIALS_NAME,
        &mut diagnostics,
    )?;
    let trust = load_one(
        json_file::load::<TrustFile>(root_dir, root, TRUST_NAME, TRUST_UNIT),
        TrustFile::empty,
        TRUST_NAME,
        &mut diagnostics,
    )?;
    Ok(LoadedSettings {
        settings,
        credentials,
        trust,
        diagnostics,
    })
}

fn load_one<T>(
    loaded: Result<Loaded<T>, json_file::LoadError>,
    empty: fn() -> T,
    name: &str,
    diagnostics: &mut Vec<String>,
) -> Result<T, super::ControlError> {
    match loaded {
        Ok(Loaded::Missing) => Ok(empty()),
        Ok(Loaded::Intact(file)) => Ok(file),
        Ok(Loaded::Salvaged { remnant }) => {
            diagnostics.push(format!(
                "{name} was torn (crash artifact); the remnant is preserved as {remnant} \
                 and a fresh empty state was started — re-enter the affected settings"
            ));
            Ok(empty())
        }
        Err(error) => Err(super::control_error(error.message())),
    }
}

pub(crate) fn save_settings(
    dir: &cap_std::fs::Dir,
    root: &Path,
    settings: &SettingsFile,
) -> Result<(), super::ControlError> {
    json_file::write(dir, root, SETTINGS_NAME, settings)
        .map_err(|error| super::control_error(format!("cannot save {SETTINGS_NAME}: {error}")))
}

pub(crate) fn save_credentials(
    dir: &cap_std::fs::Dir,
    root: &Path,
    credentials: &CredentialsFile,
) -> Result<(), super::ControlError> {
    json_file::write(dir, root, CREDENTIALS_NAME, credentials)
        .map_err(|error| super::control_error(format!("cannot save {CREDENTIALS_NAME}: {error}")))
}

pub(crate) fn save_trust(
    dir: &cap_std::fs::Dir,
    root: &Path,
    trust: &TrustFile,
) -> Result<(), super::ControlError> {
    json_file::write(dir, root, TRUST_NAME, trust)
        .map_err(|error| super::control_error(format!("cannot save {TRUST_NAME}: {error}")))
}

/// 零写信任查询（bootstrap `is_trusted` 的数据面）：撕裂视为未信任
/// （挂载的抢救路径会自愈——重批一次信任），异构/版本错位 fail-closed。
pub(crate) fn is_trusted_read_only(root: &Path, project_key: &str) -> Result<bool, String> {
    let path = root.join(TRUST_NAME);
    match std::fs::symlink_metadata(&path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(error) => {
            return Err(format!("cannot inspect {}: {error}", path.display()));
        }
        Ok(metadata) if metadata.file_type().is_symlink() => {
            return Err(format!("{} must not be a symbolic link", path.display()));
        }
        Ok(_) => {}
    }
    let text = std::fs::read_to_string(&path)
        .map_err(|error| format!("cannot read {}: {error}", path.display()))?;
    let value: serde_json::Value = match serde_json::from_str(&text) {
        Ok(value) => value,
        // 撕裂 = 崩溃残迹：视为未信任，authorize_and_mount 的抢救路径
        // 会改名残件并重建（不阻塞用户）。
        Err(_) => return Ok(false),
    };
    let file: TrustFile = serde_json::from_value(value)
        .map_err(|error| format!("{} is not a CLAT trust file: {error}", path.display()))?;
    if !file.unit.matches(TRUST_UNIT) {
        return Err(format!(
            "{} carries unit {} v{}; this build expects {} v{} and will not guess-read it",
            path.display(),
            file.unit.name,
            file.unit.version,
            TRUST_UNIT.0,
            TRUST_UNIT.1
        ));
    }
    Ok(file.projects.contains_key(project_key))
}

fn automatic_followups_default() -> bool {
    true
}
