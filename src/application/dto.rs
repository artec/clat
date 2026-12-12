use crate::model::{ModelConfig, ProviderCredentials, ProviderDescriptor};
use crate::permission::PermissionMode;
use crate::plugins::services::McpStatus;
use crate::session::id::SessionId;
use crate::session::replay::ReplayEvent;
use crate::session::use_cases::TranscriptLine;
use std::path::PathBuf;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ContextEstimateSnapshot {
    pub estimator: String,
    pub unit: String,
    pub base_prompt_estimate: u64,
    pub project_instructions_estimate: u64,
    pub runtime_context_estimate: u64,
    pub plan_policy_estimate: u64,
    pub skill_catalog_estimate: u64,
    /// Bytes of the explicitly invoked skill layer (`/skill <name>`), zero
    /// when no skill is armed for the next request (SC-2).
    pub invoked_skill_estimate: u64,
    pub task_policy_estimate: u64,
    pub goal_policy_estimate: u64,
    /// Actual memory bytes injected for the inspected request (zero when
    /// `/context` has no future prompt to search with).
    pub memory_estimate: u64,
    pub memory_budget_bytes: u64,
    pub tool_schemas_estimate: u64,
    pub history_estimate: u64,
    /// Images in the effective model history, including typed tool results,
    /// in provider projection order.
    pub image_count: u64,
    pub image_original_count: u64,
    pub image_offloaded_count: u64,
    /// Sum of currently reachable normalized attachment bytes.
    pub image_bytes: u64,
    /// Visual-token component from the same estimator used by request
    /// preflight and compaction. It is included in `history_estimate`.
    pub image_token_estimate: u64,
    pub image_token_safety_factor: u64,
    pub output_reserve_estimate: u64,
    pub input_estimate: u64,
    pub input_calibrated: bool,
    pub total_estimate: u64,
    pub tool_names: Vec<String>,
    pub skill_names: Vec<String>,
    pub skill_diagnostics: Vec<ContextSkillDiagnostic>,
}

#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize)]
pub struct ContextSkillDiagnostic {
    pub source: String,
    pub name: Option<String>,
    pub kind: String,
    pub message: String,
}

/// `/skill` 列表投影（SC-2）：三层 catalog 的 display-ready 条目加发现
/// 诊断。正文与 digest 不进 DTO——加载仍走 run 冻结 catalog 的 `skill`
/// 工具/调用解析，列表只回答"有哪些、来自哪层、什么约束"。
#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize)]
pub struct SkillsOverviewDto {
    pub entries: Vec<SkillEntryDto>,
    pub diagnostics: Vec<ContextSkillDiagnostic>,
}

#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize)]
pub struct SkillEntryDto {
    pub name: String,
    /// "bundled" | "user" | "project"
    pub source: String,
    pub requires_execution: bool,
    pub description: String,
}

/// 轻量、前端中立的工作台读模型。
///
/// 与 [`ProjectSnapshot`] 的边界刻意不同：这里不复制 transcript/replay，
/// 仅增量追平用量折叠并读取已缓存的额度；
/// 不携带 credentials，也不触发 monitor 配置。PWA、未来桌面端和 IDE
/// 可用它绘制应用壳；会话正文仍只从 journal replay / RunEvent 获得。
#[derive(Clone, Debug, PartialEq)]
pub struct WorkbenchSnapshot {
    pub builtin_availability: super::BuiltinAvailabilityMap,
    pub monitor_status: Option<String>,
    pub route_usage: Option<crate::model::Usage>,
    pub last_request_usage: Option<crate::model::Usage>,
    pub project: WorkbenchProjectSnapshot,
    pub session: WorkbenchSessionSnapshot,
    pub model: WorkbenchModelSnapshot,
    pub permission_mode: PermissionMode,
    pub plan_mode_active: bool,
    pub goal_armed: bool,
    pub mcp: McpStatusDto,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WorkbenchProjectSnapshot {
    /// Trusted Project 的规范根路径；仅供本机前端展示。
    pub root: PathBuf,
    pub name: String,
    /// 惰性 workspace 注册前为 None。
    pub workspace_id: Option<String>,
}

/// 工作台轻快照里的当前会话有界已提交输入（AG-DOGFOOD-8 / HIST-TUI-1 +
/// HIST-PWA-1）：与本地 TUI `ProjectSnapshot::input_history` 同源（journal
/// transcript 投影），仅供前端 ↑/↓ 召回浏览，不是第二份会话事实。
pub const WORKBENCH_RECENT_INPUTS_LIMIT: usize = 50;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WorkbenchSessionSnapshot {
    pub id: Option<SessionId>,
    pub summary: Option<crate::session::catalog::conversation_summary::ConversationSummary>,
    pub title: Option<String>,
    pub committed_seq: Option<u64>,
    /// 当前会话最近已提交 user 文本（旧→新，含其它客户端的提交；
    /// slash 命令与未入账 steering 不在 journal user 事件里，天然缺席）。
    pub recent_inputs: Vec<String>,
}

/// Bounded, frontend-neutral navigation row for one durable chat message.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MessageOutlineDto {
    pub renderable: bool,
    pub time_ms: i64,
    pub seq: u64,
    pub turn: u64,
    pub role: String,
    pub preview: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct WorkbenchModelSnapshot {
    pub vendor: crate::model::ModelVendor,
    pub protocol: crate::model::ModelProtocol,
    pub model: String,
    pub preset: Option<String>,
    pub active_profile: Option<String>,
    pub thinking_level: Option<crate::model::ThinkingLevel>,
    pub max_context_tokens: Option<u32>,
    /// W2b frontend-neutral tri-state source. Credentials and unrestricted
    /// provider JSON remain excluded from this lightweight snapshot.
    pub overrides: crate::model::ModelOverrides,
    /// 已解析缺省值后的单次 run token 花费护栏；0 表示关闭/无累计上限
    /// （BUDGET-1：未设置与显式 off 同样解析为 0——`None` 不再被替换
    /// 成任何本地默认硬顶，与 `effective_run_token_budget` 同源）。
    pub run_token_budget: u64,
    /// 当前冻结配置是否接受图片输入。唯一事实源是
    /// `ModelCapabilities::accepts_image_input()`；前端不得重判。
    pub image_input: bool,
}

/// Secret-free presentation frozen from the route actually used by a run.
#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize)]
pub struct RunModelSnapshot {
    pub protocol: String,
    pub model: String,
    pub vendor: Option<String>,
}

pub(super) fn matching_preset(
    config: &ModelConfig,
) -> Option<&'static crate::presets::ModelPreset> {
    config
        .preset
        .as_deref()
        .and_then(crate::presets::preset_by_id)
        .filter(|preset| {
            preset.model == config.model
                && preset.protocol == config.protocol
                && crate::presets::preset_accepts_endpoint(preset, &config.endpoint)
                && preset.request_path == config.request_path
        })
}

/// 厂商显示 key（run 快照与模型设置视图共用同一推导）：当前配置精确匹
/// 配某预设时取该预设端点识别的厂商，GLM 统一显示 "GLM"；无匹配预设
/// （自定义 profile 或被改写的路由）为 None，前端回退为纯模型名。工作
/// 台模型选择器"当前"行与每轮模型请求行因此显示同一厂商名。
pub(super) fn route_vendor_key(config: &ModelConfig) -> Option<&'static str> {
    matching_preset(config).and_then(|preset| {
        match crate::model::endpoint_vendor(preset.endpoint) {
            crate::model::ModelVendor::Glm => Some("GLM"),
            vendor => vendor.storage_key(),
        }
    })
}

impl RunModelSnapshot {
    pub(super) fn from_config(config: &ModelConfig) -> Self {
        Self {
            protocol: config.protocol.to_string(),
            model: config.model.clone(),
            vendor: route_vendor_key(config).map(str::to_owned),
        }
    }
}

#[derive(Clone, Debug)]
pub struct ProjectSnapshot {
    pub builtin_availability: super::BuiltinAvailabilityMap,
    pub session_id: Option<SessionId>,
    /// 会话右标题（effective：显式标题事件，否则首条用户消息派生的
    /// fallback；全新空会话为 None）。快照携带 + `TitleUpdated` 事件
    /// 增量更新，两路同源（title 投影）。
    pub session_title: Option<String>,
    pub transcript: Vec<TranscriptLine>,
    /// Structured replay of the active session's journal (transcript
    /// rebuild input for frontends; `transcript` above is the legacy
    /// text-flattened view until the TUI migrates).
    pub replay: Vec<ReplayEvent>,
    pub input_history: Vec<String>,
    /// Journal-derived session usage aggregate (status-bar Cache ratio).
    pub session_usage: crate::model::Usage,
    /// Journal-derived per-route usage buckets (INV-C1：Cache 段按当前
    /// 模型路由取桶，键由内部 `model_route_key` 规则生成）。
    pub usage_routes: std::collections::BTreeMap<String, crate::model::Usage>,
    /// Journal-derived most recent request usage (status-bar Context).
    pub last_request_usage: Option<crate::model::Usage>,
    pub config: ModelConfig,
    pub credentials: ProviderCredentials,
    pub provider_descriptors: Vec<ProviderDescriptor>,
    pub mcp: McpStatusDto,
}

#[derive(Clone, Debug, Default, Eq, PartialEq, serde::Serialize)]
pub struct McpStatusDto {
    pub configured: usize,
    pub connected: usize,
    /// 仍在后台连接中的 server 数（`configured − connected − failed`；
    /// 启动落定后为 0——docs/todo/mcp-async-startup.md INV-M4）。
    pub connecting: usize,
    pub failures: Vec<String>,
    pub servers: Vec<McpServerInfoDto>,
}

#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize)]
pub struct McpServerInfoDto {
    pub name: String,
    pub server_version: String,
    pub protocol_version: String,
    /// 该服务器注册进 Tool Registry 的工具数（/mcp 视图用）。
    pub tools: usize,
    /// 传输类型 `"stdio"` / `"http"`（/mcp 视图用）。
    pub transport: String,
}

impl From<&McpStatus> for McpStatusDto {
    fn from(status: &McpStatus) -> Self {
        let snapshot = status.snapshot();
        Self {
            configured: snapshot.configured,
            connected: snapshot.connected,
            connecting: snapshot.connecting,
            failures: snapshot.failures,
            servers: snapshot
                .servers
                .iter()
                .map(|server| McpServerInfoDto {
                    name: server.name.clone(),
                    server_version: server.server_version.clone(),
                    protocol_version: server.protocol_version.clone(),
                    tools: server.tools,
                    transport: server.transport.clone(),
                })
                .collect(),
        }
    }
}

#[derive(Clone, Debug)]
pub struct SessionSnapshot {
    pub id: SessionId,
    /// 见 `ProjectSnapshot::session_title`（同源：title 投影）。
    pub session_title: Option<String>,
    pub transcript: Vec<TranscriptLine>,
    /// Structured replay of this session's journal (see `ProjectSnapshot::
    /// replay`).
    pub replay: Vec<ReplayEvent>,
    /// Journal-derived session stats of the target session (see
    /// `ProjectSnapshot::session_usage`).
    pub session_usage: crate::model::Usage,
    pub usage_routes: std::collections::BTreeMap<String, crate::model::Usage>,
    pub last_request_usage: Option<crate::model::Usage>,
    pub input_history: Vec<String>,
}

/// 工作区枚举行（MP-1 §5：多项目地基 API，v1 无 UI 消费方——
/// `workspaces()` / `active_workspace()`）。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WorkspaceInfo {
    pub id: String,
    /// realpath 规范形（注册时盖章）。
    pub path: String,
    pub title: String,
    pub session_ids: Vec<String>,
    /// 该工作区自己的当前会话（None = Fresh）。
    pub active_session_id: Option<String>,
}
