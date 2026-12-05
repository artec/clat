//! dsh 模式的事件归约与后端编排接线（D-2 §1.3/§2/§3）——与本地
//! `run_events.rs` 对称的 App 线程侧。`DshState` 是 App 上的 dsh 会话
//! 状态（local 模式恒 None）；三根工作线程只发 `DshEvent`，本文件把
//! 事件归约进 conversation/弹框/phase/usage（§1.3 分工铁律：
//! conversation 与 DshState 只在 App 线程被碰）。
//!
//! 帧拦截次序（§3 表）：`session/title` → App.session_title（不进
//! 转录）；`turn/start|end` → running/phase；`sandbox/mode` → preset
//! 投影（latest-wins，不做落定文本匹配——宿主现行文本与设计档案引用
//! 不一致，事件类型才是稳定源）；`request/context` → contextWindow
//! 投影（models 应答无此字段）；`assistant/message` usage → DshUsageAcc
//! （DSH 三计数不相交，显式换算）；词汇违规 → 计数 + flash；其余进
//! `DshTranscript`。

mod history;
use super::*;
use crate::dsh::backend::{self, DshEvent, DshTask, TaskReply};
use crate::dsh::client::DshClient;
use crate::dsh::frames::{DshFrame, event_vocabulary_violation};
use crate::dsh::transcript::DshTranscript;
use crate::interaction::AskAnswer;
use crate::session::event::SessionEvent;
use serde_json::Value;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, SyncSender, TryRecvError};

/// 断线自动重连间隔（§0-2 负责人拍板：断线即自动重连，刷新循环驱
/// 动重试，状态栏同步显示重连中）。
const DSH_RECONNECT_INTERVAL: Duration = Duration::from_secs(2);

/// DSH usage 口径（§0-5）：`inputTokens` 仅未缓存部分、缓存在
/// `cacheReadTokens`（llm/types.ts:130 三计数不相交）——在适配层
/// 显式换算，不伪造 CLAT `Usage` 字段（本地口径 input 含缓存，公式
/// 不可移植）。
pub(crate) struct DshUsageAcc {
    input: u64,
    cache_read: Option<u64>,
}

impl DshUsageAcc {
    fn new() -> Self {
        Self {
            input: 0,
            cache_read: None,
        }
    }

    fn observe(&mut self, usage: &Value) {
        if let Some(input) = usage.get("inputTokens").and_then(Value::as_u64) {
            self.input = input;
        }
        // 字段缺席 = 宿主未上报缓存计数：保留旧值（不清零——与本地
        // "未上报不覆盖"同纪律）。
        if let Some(cache) = usage.get("cacheReadTokens").and_then(Value::as_u64) {
            self.cache_read = Some(cache);
        }
    }

    /// Cache 命中率 = cacheRead / (input + cacheRead)，两位小数同本地
    /// 格式；无缓存计数或分母 0 → None（段隐藏）。
    fn cache_percent(&self) -> Option<String> {
        let cached = self.cache_read?;
        let total = self.input.saturating_add(cached);
        if total == 0 {
            return None;
        }
        Some(format!("{:.2}", cached as f64 / total as f64 * 100.0))
    }

    /// Context 分子 = input + cacheRead（下一次请求的近似起点）。
    fn context_current(&self) -> u64 {
        self.input.saturating_add(self.cache_read.unwrap_or(0))
    }
}

/// 宿主 preset journal 值 → 输入框右上角显示词汇（§2.6：与 web 端
/// transform 后的产品标签一致；未知/自定义值原样显示 name）。
#[cfg(test)]
pub(crate) fn dsh_preset_label(preset: &str) -> String {
    dsh_preset_label_localized(preset, LocaleContext::default())
}
pub(crate) fn dsh_preset_label_localized(preset: &str, locale: LocaleContext) -> String {
    let key = match preset {
        "read-only" => "web.read_only",
        "workspace-write" => "tui.workspace_write",
        "danger-full-access" => "web.full_access",
        other => return other.to_owned(),
    };
    locale.text(key).into()
}

/// 在途审批：rpc 关联 + 决定通道（弹框键位路径零改动——决定经通道
/// 由 App 线程排水，组装 Respond 载荷）。
pub(crate) struct DshPendingApproval {
    rpc_id: String,
    session_id: String,
    approval_id: String,
    decision_rx: Receiver<PermissionDecision>,
}

/// 在途问答：多题推进状态机（D-1 逐题推进迁此）+ 当前题应答通道。
pub(crate) struct DshPendingQuestion {
    rpc_id: String,
    session_id: String,
    questions: Vec<Value>,
    index: usize,
    answers: Vec<Value>,
    answer_rx: Receiver<AskAnswer>,
}

/// 模型展示名索引（标题栏标签，2026-08-23 负责人 dogfood 反馈：标签
/// 此前拼裸 id——`deepseek-official · deepseek-v4-flash`；web 端与
/// /model picker 显示的是 `groups[].name` / `models[].name`）。来自
/// `session.models` 应答（启动 prime + /model 刷新共用）；索引未命中
/// 诚实回落裸 id，不编名字。
#[derive(Default)]
struct ModelNameIndex {
    providers: std::collections::BTreeMap<String, String>,
    models: std::collections::BTreeMap<(String, String), String>,
    /// (provider, model) id 对 → 该模型的档位表 [(id, name)]（宿主
    /// adapter 自有词汇，展示序即宿主序；缺席 = 无推理档位）。
    efforts: std::collections::BTreeMap<(String, String), Vec<(String, String)>>,
}

impl ModelNameIndex {
    fn fold(&mut self, value: &Value) {
        let Some(groups) = value.get("groups").and_then(Value::as_array) else {
            return;
        };
        for group in groups {
            let (Some(id), Some(name)) = (
                group.get("id").and_then(Value::as_str),
                group.get("name").and_then(Value::as_str),
            ) else {
                continue;
            };
            self.providers.insert(id.to_owned(), name.to_owned());
            if let Some(models) = group.get("models").and_then(Value::as_array) {
                for model in models {
                    let Some(model_id) = model.get("id").and_then(Value::as_str) else {
                        continue;
                    };
                    if let Some(model_name) = model.get("name").and_then(Value::as_str) {
                        self.models
                            .insert((id.to_owned(), model_id.to_owned()), model_name.to_owned());
                    }
                    // 档位表（档位接入 2026-08-23）：reasoning.efforts 的
                    // adapter 自有 id + 展示名；字段缺席 = 无档位模型。
                    if let Some(efforts) = model
                        .get("reasoning")
                        .and_then(|r| r.get("efforts"))
                        .and_then(Value::as_array)
                    {
                        let table = efforts
                            .iter()
                            .filter_map(|effort| {
                                Some((
                                    effort.get("id").and_then(Value::as_str)?.to_owned(),
                                    effort
                                        .get("name")
                                        .and_then(Value::as_str)
                                        .unwrap_or_default()
                                        .to_owned(),
                                ))
                            })
                            .collect::<Vec<_>>();
                        if !table.is_empty() {
                            self.efforts
                                .insert((id.to_owned(), model_id.to_owned()), table);
                        }
                    }
                }
            }
        }
    }

    fn provider_name(&self, id: &str) -> Option<&str> {
        self.providers.get(id).map(String::as_str)
    }

    fn model_name(&self, provider: &str, model: &str) -> Option<&str> {
        self.models
            .get(&(provider.to_owned(), model.to_owned()))
            .map(String::as_str)
    }

    /// 该模型的档位表（无档位模型 → None 或空）。
    fn efforts_for(&self, provider: &str, model: &str) -> &[(String, String)] {
        self.efforts
            .get(&(provider.to_owned(), model.to_owned()))
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }
}

/// App 上的 dsh 会话状态（§1.1；running 不在此——App.running 是唯一
/// 事实源，键位/输入框标题/标题栏状态字全读它，防双源漂移）。
pub(crate) struct DshState {
    pub(crate) connected: bool,
    client: DshClient,
    port: u16,
    /// DV-9/S3：世代 + cookie（下行开路与 client 重建依赖；连接事件
    // 写入）。
    era: crate::dsh::client::DshEra,
    cookie: Option<String>,
    describe: Value,
    pub(crate) model_label: String,
    /// 当前选择的原始 id 对（provider, model）——标签经名字索引解析成
    /// 展示名（describe / request/context / selectModel / models.current
    /// 四路来源统一走 `set_model_ids`）。
    model_ids: (String, String),
    /// 模型目录名字索引（启动 prime 一次 + /model 刷新）。
    model_names: ModelNameIndex,
    /// 名字目录 prime 只发一次（每连接；目录是宿主全局的）。
    names_primed: bool,
    /// 当前生效档位的原始 id（档位接入 2026-08-23）：latest-wins，
    /// 来源 request/header.config.reasoningEffort（历史 fold + 实时）、
    /// models.current.reasoningEffort、selectModel 落定回执；缺席 =
    /// 该选择不带档位（标题栏档位段隐藏）。展示名经 efforts 表解析。
    current_effort: Option<String>,
    transcript: DshTranscript,
    current_session: Option<String>,
    pending_round_start: Option<(u64, i64)>,
    pub(crate) session_tail: String,
    /// 词汇违规计数（INV-D8 呈现：状态栏 flash + 标题栏 ⚠）。
    pub(crate) unknown_events: usize,
    /// 会话区顶部通知条文本（断线/重连中/流错误）。
    pub(crate) banner: Option<clat_core::client_ports::presentation::PresentedText>,
    reconnect_at: Option<Instant>,
    reconnecting: bool,
    ws_open: bool,
    /// preset journal 值（latest-wins fold `sandbox/mode`）。
    pub(crate) preset: Option<String>,
    /// contextWindow（latest-wins fold `request/context`；缺席隐藏段）。
    pub(crate) context_window: Option<u64>,
    usage: DshUsageAcc,
    pending_approval: Option<DshPendingApproval>,
    pending_question: Option<DshPendingQuestion>,
    tasks: Sender<DshTask>,
    events: SyncSender<DshEvent>,
    /// 当前 WS 连接代际（审计 P2-2）：每次开新一对 downlink 自增；
    /// 旧代际泵的 Frame/LinkDown 一概作废（迟到断线不得把健康的新
    /// 连接再标成断线，重复流不得造成文本重复）。
    pub(crate) generation: u64,
    /// 代际的线程共享镜像：App 写、下行泵读（发现退役即静默弃连接）。
    epoch: Arc<AtomicU64>,
    /// 目标会话的整页历史装载在途（审计 P1-1）：live 帧先入
    /// `staged_events` 暂存，回执后统一补放——装载阶段由显式状态表达，
    /// 不再从「视图是否为空」反推。
    history_loading: bool,
    /// Earliest raw event seq in the loaded DSH page; this is the exclusive
    /// `beforeSeq` cursor for the next older page.
    history_before_seq: Option<u64>,
    /// 当前会话的 workspace（会话级真来源，2026-08-24 负责人对齐：
    /// clat dsh 是宿主的终端客户端——和 3080 页面同位，显示的是会话
    /// 所属项目目录，与 clat 的本地运行目录无关；本地目录只在本地
    /// 模式有语义）。来源：Restore 回执带回的会话 cwd / 收养 Create
    /// 的目标 workspace。缺席回落 describe.cwd——那是**宿主进程目录**
    ///（host.ts:39），被我们 spawn 时恰为本地运行目录，仅作降级。
    workspace: Option<String>,
    /// 在途收养（/resume）：目标 (sessionId, workspace)——Created 回
    /// 执按 id 匹配后 workspace 跟随；失败（session-conflict 等）停
    /// 留原会话，workspace 不动。
    pending_adoption: Option<(String, String)>,
    staged_events: Vec<SessionEvent>,
    /// 本进程 spawn 的宿主句柄（退出清理拍板 2026-08-23：Drop 时带走
    /// ——探测直连的宿主从不在此）。FIX-3/CA-03：进程组句柄，Drop 经
    /// connect::terminate_dsh_host 树级清理（unix 进程组 / Windows
    /// Job Object）。
    spawned_host: Option<crate::dsh::connect::OwnedDshHost>,
}

impl Drop for DshState {
    fn drop(&mut self) {
        // 退出清理：clat dsh 退出（含 panic unwind）时带走自己 spawn 的
        // 宿主，不留孤儿——整棵进程树（FIX-3/CA-03：TERM 宽限 → 组
        // KILL → 有界收割；超宽限如实上报，不无限阻塞）。DSH journal
        // 逐事件落盘、崩溃安全由宿主自身保证。
        if let Some(child) = self.spawned_host.take()
            && let Err(warning) = child.terminate()
        {
            eprintln!("clat: dsh: {warning}");
        }
    }
}

impl DshState {
    pub(super) fn has_selected_model(&self) -> bool {
        let model = self.model_ids.1.trim();
        !model.is_empty() && model != "?"
    }

    pub(super) fn new(
        port: u16,
        describe: Value,
        tasks: Sender<DshTask>,
        events: SyncSender<DshEvent>,
    ) -> Self {
        let model_ids = (
            describe
                .get("provider")
                .and_then(Value::as_str)
                .unwrap_or("?")
                .to_owned(),
            describe
                .get("model")
                .and_then(Value::as_str)
                .unwrap_or("?")
                .to_owned(),
        );
        let model_label = format!("{} · {}", model_ids.0, model_ids.1);
        Self {
            connected: true,
            client: DshClient::new(port),
            port,
            era: crate::dsh::client::DshEra::Legacy,
            cookie: None,
            describe,
            model_label,
            model_ids,
            model_names: ModelNameIndex::default(),
            names_primed: false,
            current_effort: None,
            transcript: DshTranscript::new(),
            current_session: None,
            pending_round_start: None,
            session_tail: String::new(),
            unknown_events: 0,
            banner: None,
            reconnect_at: None,
            reconnecting: false,
            ws_open: false,
            preset: None,
            context_window: None,
            usage: DshUsageAcc::new(),
            pending_approval: None,
            pending_question: None,
            tasks,
            events,
            generation: 0,
            epoch: Arc::new(AtomicU64::new(0)),
            history_loading: false,
            history_before_seq: None,
            staged_events: Vec::new(),
            workspace: None,
            pending_adoption: None,
            spawned_host: None,
        }
    }

    /// 收下一次连接/重连的宿主句柄：旧的（本进程 spawn 的）**整树**
    /// 带走，新的入座（None = 探测直连，不持有）。
    fn adopt_spawned_host(&mut self, child: Option<crate::dsh::connect::OwnedDshHost>) {
        if let Some(old) = self.spawned_host.take()
            && let Err(warning) = old.terminate()
        {
            eprintln!("clat: dsh: {warning}");
        }
        self.spawned_host = child;
    }

    /// 设置当前选择（原始 id）并重解析标签：展示名优先（名字索引），
    /// 未命中诚实回落裸 id（describe / request/context / selectModel /
    /// models.current 四路来源统一入口）。
    fn set_model_ids(&mut self, provider: &str, model: &str) {
        self.model_ids = (provider.to_owned(), model.to_owned());
        self.refresh_model_label();
    }

    /// 依当前 id 对 + 名字索引重解析标签。索引更新后调用让已知的裸 id
    /// 升级为展示名。
    fn refresh_model_label(&mut self) {
        let (provider_id, model_id) = self.model_ids.clone();
        let provider = self
            .model_names
            .provider_name(&provider_id)
            .unwrap_or(provider_id.as_str())
            .to_owned();
        let model = self
            .model_names
            .model_name(&provider_id, &model_id)
            .unwrap_or(model_id.as_str())
            .to_owned();
        self.model_label = format!("{provider} · {model}");
    }

    /// 折入 models 目录应答：名字索引 + `current` 校正（会话权威选择，
    /// 兼收无 request/context 的新会话）+ 标签重解析。current 自带
    /// reasoningEffort——档位一并落位（缺席 = 该选择不带档位）。
    fn fold_model_catalog(&mut self, value: &Value) {
        self.model_names.fold(value);
        let current = value.get("current");
        let effort = current
            .and_then(|c| c.get("reasoningEffort"))
            .and_then(Value::as_str)
            .map(str::to_owned);
        match (
            current
                .and_then(|c| c.get("provider"))
                .and_then(Value::as_str),
            current.and_then(|c| c.get("model")).and_then(Value::as_str),
        ) {
            (Some(provider), Some(model)) => {
                self.set_model_ids(provider, model);
                self.current_effort = effort;
            }
            _ => self.refresh_model_label(),
        }
    }

    /// `request/context` 投影（会话级真来源，审计 P2-4 + 名字解析）：
    /// contextWindow 与 provider/model 一并落位——切换到不同模型的旧
    /// 会话后，标题栏不残留前一会话的模型（describe 是宿主级快照，
    /// 不随会话走）。
    fn apply_request_context(&mut self, event: &SessionEvent) {
        if let Some(window) = event.data.get("contextWindow").and_then(Value::as_u64) {
            self.context_window = Some(window);
        }
        if let (Some(provider), Some(model)) = (
            event.data.get("provider").and_then(Value::as_str),
            event.data.get("model").and_then(Value::as_str),
        ) {
            self.set_model_ids(provider, model);
        }
    }

    /// `request/header` 投影（档位接入 2026-08-23）：header.config 是
    /// 请求构建的权威快照——provider/model/reasoningEffort 一并重投影
    ///（历史 fold 与实时共用；切换会话后档位由此恢复，不必等下一个
    /// request/context）。effort 缺席 = 清除（该请求不带档位）。
    fn apply_request_header(&mut self, event: &SessionEvent) {
        let Some(config) = event
            .data
            .get("header")
            .and_then(|header| header.get("config"))
        else {
            return;
        };
        let effort = config
            .get("reasoningEffort")
            .and_then(Value::as_str)
            .map(str::to_owned);
        if let (Some(provider), Some(model)) = (
            config.get("provider").and_then(Value::as_str),
            config.get("model").and_then(Value::as_str),
        ) {
            self.set_model_ids(provider, model);
        }
        self.current_effort = effort;
    }

    /// 当前模型的档位表（[(id, name)]，宿主展示序；空 = 无档位模型）。
    fn current_efforts(&self) -> &[(String, String)] {
        let (provider, model) = &self.model_ids;
        self.model_names.efforts_for(provider, model)
    }

    /// 标题栏档位段：当前档位的展示名（efforts 表解析，未命中回落
    /// 裸 id——宿主自定义档位 id 原样可见；无档位 → None 隐藏段）。
    pub(super) fn effort_display(&self) -> Option<String> {
        let id = self.current_effort.as_deref()?;
        let name = self
            .current_efforts()
            .iter()
            .find(|(effort_id, _)| effort_id == id)
            .map(|(_, name)| name.clone())
            .unwrap_or_else(|| id.to_owned());
        Some(name)
    }

    /// 下一个档位 id（循环）：当前档位在表内 → 其后一个（回绕）；
    /// 未设/不在表（宿主自定义 id）→ 首档（宿主展示序）。空表 → None
    ///（无推理档位的模型）。
    fn next_effort(&self) -> Option<String> {
        let efforts = self.current_efforts();
        let first = efforts.first().map(|(id, _)| id.clone())?;
        let next = self
            .current_effort
            .as_deref()
            .and_then(|current| efforts.iter().position(|(id, _)| id == current))
            .map(|index| efforts[(index + 1) % efforts.len()].0.clone())
            .unwrap_or(first);
        Some(next)
    }

    /// 当前显示根：会话 workspace 优先（会话级真来源），缺席回落
    /// describe.cwd（宿主进程目录——诚实降级，标题栏第二行与状态栏
    /// 同源；/new 亦从这里继承新会话的 workspace）。
    pub(crate) fn cwd(&self) -> String {
        self.workspace.clone().unwrap_or_else(|| {
            self.describe
                .get("cwd")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned()
        })
    }

    /// 断线重连的下次唤醒点（主循环 repaint deadline 融合；连接在途
    /// 或已连时不产生唤醒需求）。
    pub(crate) fn reconnect_deadline(&self) -> Option<Instant> {
        if !self.connected && !self.reconnecting {
            self.reconnect_at
        } else {
            None
        }
    }

    /// 当前（mux 过滤目标）会话 id。
    pub(crate) fn current_session(&self) -> Option<&str> {
        self.current_session.as_deref()
    }

    /// 快照测试钩子：标记 WS 已开（快照不触网，跳过真实 downlink）。
    #[cfg(all(test, feature = "runtime-tests"))]
    pub(crate) fn test_mark_ws_open(&mut self) {
        self.ws_open = true;
    }

    /// 测试钩子：模拟「一对新代际 downlink 已打开」（不触网——代际
    /// 过滤的判别腿用：随后旧代际的 Frame/LinkDown 必须被作废）。
    #[cfg(all(test, feature = "runtime-tests"))]
    pub(crate) fn test_simulate_stream_generation(&mut self) {
        self.generation += 1;
        self.epoch.store(self.generation, Ordering::SeqCst);
        self.ws_open = true;
    }

    /// 测试钩子：把重连排程拨到过去（poll_dsh 立即到期）。
    #[cfg(all(test, feature = "runtime-tests"))]
    pub(crate) fn test_due_reconnect_now(&mut self) {
        if self.reconnect_at.is_some() {
            self.reconnect_at = Some(Instant::now() - DSH_RECONNECT_INTERVAL);
        }
    }

    pub(crate) fn send_task(&self, task: DshTask) {
        let _ = self.tasks.send(task);
    }
}

impl App {
    /// UiEvent::Dsh 的归口（§1.3：四变体）。
    pub(super) fn handle_dsh_event(&mut self, event: DshEvent) {
        match event {
            DshEvent::Frame { generation, frame } => self.handle_dsh_frame(generation, frame),
            DshEvent::Reply(reply) => self.handle_dsh_reply(reply),
            DshEvent::LinkDown { generation, reason } => {
                self.handle_dsh_link_down(generation, reason);
            }
            DshEvent::Reconnected {
                port,
                describe,
                era,
                cookie,
                child,
            } => {
                self.handle_dsh_reconnected(port, describe, era, cookie, child);
            }
        }
    }

    /// 每帧轮询（与 expire_status/poll_loading 同排）：自动重连排程 +
    /// 审批/问答应答排水（App 线程消费通道，弹框键位路径零改动）。
    pub(super) fn poll_dsh(&mut self) {
        let Some(dsh) = self.dsh.as_mut() else {
            return;
        };
        // 自动重连（§0-2）：到点且无在途任务 → 发 Reconnect。
        if !dsh.connected
            && !dsh.reconnecting
            && dsh.reconnect_at.is_some_and(|at| at <= Instant::now())
        {
            dsh.reconnecting = true;
            dsh.reconnect_at = None;
            dsh.send_task(DshTask::Reconnect);
        }
        let approval = dsh.pending_approval.take();
        let question = dsh.pending_question.take();
        // 审批决定排水。
        if let Some(pending) = approval {
            match pending.decision_rx.try_recv() {
                Ok(decision) => {
                    let outcome = if matches!(decision, PermissionDecision::Allow) {
                        "allowed-once"
                    } else {
                        "rejected"
                    };
                    if let Some(dsh) = self.dsh.as_ref() {
                        dsh.send_task(DshTask::Respond {
                            rpc_id: pending.rpc_id,
                            result: backend::approval_response(
                                &pending.session_id,
                                &pending.approval_id,
                                outcome,
                            ),
                        });
                    }
                    self.pending_permission = None;
                    self.flash_message(
                        UiMessage::new("tui.message_approval_value")
                            .arg("outcome", (outcome).to_string()),
                    );
                }
                Err(TryRecvError::Empty) => {
                    if let Some(dsh) = self.dsh.as_mut() {
                        dsh.pending_approval = Some(pending);
                    }
                }
                Err(TryRecvError::Disconnected) => self.pending_permission = None,
            }
        }
        // 问答应答排水（多题推进）。
        if let Some(pending) = question {
            match pending.answer_rx.try_recv() {
                Ok(answer) => self.dsh_advance_question(pending, answer),
                Err(TryRecvError::Empty) => {
                    if let Some(dsh) = self.dsh.as_mut() {
                        dsh.pending_question = Some(pending);
                    }
                }
                Err(TryRecvError::Disconnected) => {}
            }
        }
    }

    /// 一题应答落位：累积 → 下一题弹框 / 末题发全量；Declined → 整个
    /// rpc 取消（Esc 语义，宿主 claimQuestion 走 cancelled 分支）。
    fn dsh_advance_question(&mut self, mut pending: DshPendingQuestion, answer: AskAnswer) {
        let question = pending
            .questions
            .get(pending.index)
            .cloned()
            .unwrap_or(Value::Null);
        let id = question.get("id").cloned().unwrap_or(Value::Null);
        if matches!(answer, AskAnswer::Declined) {
            if let Some(dsh) = self.dsh.as_mut() {
                dsh.send_task(DshTask::Respond {
                    rpc_id: pending.rpc_id,
                    result: backend::question_cancelled_response(),
                });
            }
            self.pending_ask_user = None;
            self.flash_message(UiMessage::new("tui.dsh_question_cancelled"));
            return;
        }
        let entry = match answer {
            AskAnswer::Selected(label) => backend::question_answer_entry(&id, vec![label], None),
            AskAnswer::Custom(text) => backend::question_answer_entry(&id, Vec::new(), Some(text)),
            AskAnswer::Declined => unreachable!("handled above"),
        };
        pending.answers.push(entry);
        if pending.index + 1 < pending.questions.len() {
            pending.index += 1;
            // 下一题弹框（§2.5：(i/N) 前缀融入题面；单题不加——与 local
            // ask 弹框同构）。
            let next = pending.questions[pending.index].clone();
            let (answer_tx, answer_rx) = mpsc::channel();
            self.pending_ask_user = Some(dsh_ask_dialog(
                next,
                pending.index,
                pending.questions.len(),
                answer_tx,
            ));
            pending.answer_rx = answer_rx;
            if let Some(dsh) = self.dsh.as_mut() {
                dsh.pending_question = Some(pending);
            }
            return;
        }
        let session_id = pending.session_id.clone();
        let rpc_id = pending.rpc_id.clone();
        let answers = std::mem::take(&mut pending.answers);
        if let Some(dsh) = self.dsh.as_mut() {
            dsh.send_task(DshTask::Respond {
                rpc_id,
                result: backend::question_answer_response(&session_id, answers),
            });
        }
        self.pending_ask_user = None;
        self.flash_message(UiMessage::new("tui.dsh_question_answered"));
    }

    // ---- 连接生命周期 ----

    fn handle_dsh_link_down(&mut self, generation: u64, reason: String) {
        if self.dsh_connect.is_some() {
            // 初始连接失败：报错退出（D-1 语义——启动是单次尝试）。
            // DV-10/C：不自带 `clat: ` 前缀——打印点（tui::run 的
            // close_error 出口）会统一加一层。
            self.close_error = Some(format!("dsh: {reason}"));
            self.should_quit = true;
            return;
        }
        // 代际过滤（审计 P2-2）：旧代际泵的迟到断线与当前连接无关，
        // 作废——否则瞬时 WS 故障重连成功后，旧流的死讯会把健康的
        // 新连接再标成断线，引发重连抖动。
        if let Some(dsh) = self.dsh.as_ref()
            && dsh.generation != generation
        {
            return;
        }
        let mut flash = None;
        if let Some(dsh) = self.dsh.as_mut()
            && dsh.connected
        {
            dsh.connected = false;
            dsh.pending_round_start = None;
            dsh.reconnect_at = Some(Instant::now() + DSH_RECONNECT_INTERVAL);
            dsh.banner = Some(
                UiMessage::new("tui.message_disconnected_value_reconnecting")
                    .arg("reason", (reason).to_string())
                    .into(),
            );
            flash = Some(UiMessage::new("tui.dsh_reconnecting"));
        }
        // running 归约以 turn 帧为准；断线期间无帧可依，先落 false。
        self.running = false;
        self.conversation.stop_live_clock();
        self.phases.finish();
        if let Some(message) = flash {
            self.flash_status(message);
        }
    }

    fn handle_dsh_reconnected(
        &mut self,
        port: u16,
        describe: Value,
        era: crate::dsh::client::DshEra,
        cookie: Option<String>,
        child: Option<crate::dsh::connect::OwnedDshHost>,
    ) {
        if self.dsh_connect.is_some() {
            // 初始连接落地：消费连接占位，构造 DshState、起 HTTP worker
            //（复用连接期的 DshEvent 通道与 UiEvent 转发线程——由 run()
            // 安装），恢复最近活跃会话（§1.0 启动序列）。
            let (_, events_tx) = self.dsh_connect.take().expect("checked above");
            let (task_tx, task_rx) = mpsc::channel::<DshTask>();
            let era_client = negotiated_client(port, era, cookie.as_deref());
            backend::spawn_worker(era_client.clone(), port, task_rx, events_tx.clone());
            let mut dsh = DshState::new(port, describe, task_tx, events_tx);
            dsh.client = era_client;
            dsh.era = era;
            dsh.cookie = cookie;
            dsh.adopt_spawned_host(child);
            self.default_status = abbreviate_home(std::path::Path::new(&dsh.cwd()));
            // 拍板 A：优先恢复自己上次打开的会话（记忆缺席/已删回落
            // 宿主列表头）。
            let prefer = crate::dsh::last_session::read_last_session_at(&self.dsh_memory_path);
            dsh.send_task(DshTask::Restore { prefer });
            self.dsh = Some(dsh);
            self.status = self.default_status.clone();
            self.status_presentation = None;
            self.status_until = None;
            self.flash_message(UiMessage::new("tui.dsh_restoring"));
            return;
        }
        // 重连成功：换 client/port/describe，App 线程重开一对新代际
        // WS（旧泵自此作废；mux 基线自带 pending 审批/问答重放，弹框
        // 自然恢复）。
        if let Some(dsh) = self.dsh.as_mut() {
            dsh.port = port;
            let era_client = negotiated_client(port, era, cookie.as_deref());
            dsh.client = era_client;
            dsh.era = era;
            dsh.cookie = cookie;
            dsh.describe = describe;
            // 宿主句柄的归属甄别（审计 P1-4）：只有本次重连真的 respawn
            // 了宿主（child = Some）才换句柄；探测直连（child = None）
            // 时命中端口的很可能正是我们自己 spawn 且仍健在的宿主——
            // 保留原句柄，绝不能把瞬时的 WS 故障升级成「杀掉自家宿主
            // 再复活」。若原宿主确已死、端口被外部宿主接管，保留的
            // 旧句柄在 Drop 时 kill 只是无害的失败操作。
            if child.is_some() {
                dsh.adopt_spawned_host(child);
            }
            // 重连后的 describe 是宿主级快照：先按它落 id（名字索引
            // 跨重连保留，标签随之重解析）。
            let describe_ids = (
                dsh.describe
                    .get("provider")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
                dsh.describe
                    .get("model")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
            );
            if let (Some(provider), Some(model)) = describe_ids {
                dsh.set_model_ids(&provider, &model);
            }
        }
        let outcome = self.dsh_open_downlink_pair();
        let mut flash = None;
        if let Some(dsh) = self.dsh.as_mut() {
            match outcome {
                Ok(()) => {
                    dsh.ws_open = true;
                    dsh.connected = true;
                    dsh.reconnecting = false;
                    dsh.reconnect_at = None;
                    dsh.banner = None;
                    flash = Some(UiMessage::new("tui.dsh_reconnected_status"));
                }
                Err(message) => {
                    dsh.connected = false;
                    dsh.reconnecting = false;
                    dsh.reconnect_at = Some(Instant::now() + DSH_RECONNECT_INTERVAL);
                    dsh.banner = Some(
                        UiMessage::new("tui.message_reconnect_failed_value_reconnecting")
                            .arg("message", (message).to_string())
                            .into(),
                    );
                }
            }
        }
        if let Some(message) = flash {
            self.flash_status(message);
        }
    }

    /// 启动序列/切换共用的开 WS 步骤（设计 §1.0：历史装载后开双 WS，
    /// 等 Subscribed → baseline）。
    fn dsh_open_downlinks(&mut self) {
        if self.dsh.as_ref().is_none_or(|dsh| dsh.ws_open) {
            return;
        }
        match self.dsh_open_downlink_pair() {
            Ok(()) => {
                if let Some(dsh) = self.dsh.as_mut() {
                    dsh.ws_open = true;
                }
            }
            Err(message) => {
                if let Some(dsh) = self.dsh.as_mut() {
                    dsh.connected = false;
                    dsh.reconnect_at = Some(Instant::now() + DSH_RECONNECT_INTERVAL);
                    dsh.banner = Some(
                        UiMessage::new("tui.message_stream_failed_value_reconnecting")
                            .arg("message", (message).to_string())
                            .into(),
                    );
                }
            }
        }
    }

    /// 开一对新代际 downlink（mux + host）。自增代际并写入 epoch——
    /// 旧代际泵自此退役（其后续帧/断线被 App 按代际作废，泵线程在
    /// 下一条消息后自行退出弃连接）。部分失败（mux 成、host 败）同样
    /// 已完成自增：孤儿的 mux 泵属当前代际，数据仍可用；下一次重连
    /// 再自增后自然作废。
    fn dsh_open_downlink_pair(&mut self) -> Result<(), String> {
        let Some(dsh) = self.dsh.as_mut() else {
            return Ok(());
        };
        dsh.generation += 1;
        dsh.epoch.store(dsh.generation, Ordering::SeqCst);
        let generation = dsh.generation;
        let port = dsh.port;
        if dsh.era == crate::dsh::client::DshEra::Typert {
            // DV-9/S3：一条 mux 连接承载 follow/$events/control 三逻辑
            // 流；控制器移交 worker（History 的 follow 切换在 worker 侧）。
            let cookie = dsh
                .cookie
                .clone()
                .ok_or_else(|| "typert host without a session cookie".to_owned())?;
            let session = dsh.current_session.clone();
            let controller = crate::dsh::mux::open(
                port,
                &cookie,
                session.as_deref(),
                dsh.events.clone(),
                generation,
                &dsh.epoch,
            )
            .map_err(|error| format!("cannot open the typert mux: {error}"))?;
            dsh.send_task(DshTask::AdoptMux { controller });
            return Ok(());
        }
        backend::open_downlink(port, "/api/events.mux", &dsh.events, generation, &dsh.epoch)
            .and_then(|()| {
                backend::open_downlink(
                    port,
                    "/api/events.host",
                    &dsh.events,
                    generation,
                    &dsh.epoch,
                )
            })
    }

    // ---- HTTP 应答归约 ----

    fn handle_dsh_reply(&mut self, reply: TaskReply) {
        match reply {
            TaskReply::Restored { session, cwd } => match session {
                Some(session) => {
                    // 恢复带回会话自己的 workspace——显示与 /new 继承
                    // 都以它为准（describe.cwd 是宿主进程目录，此前被
                    // 误当会话项目显示）。
                    // FIX-4/CA-04：workspace 是会话级状态，`Restored` 按
                    // 回执**覆盖**——None 也是覆盖（清除 → 回落
                    // describe.cwd）。不清除会让上一会话的 workspace
                    // 遮住回落，并被随后的 /new 继承到错误目录。
                    match cwd {
                        Some(cwd) => self.dsh_set_workspace(cwd),
                        None => self.dsh_clear_workspace(),
                    }
                    self.dsh_switch_session(session);
                }
                None => {
                    self.flash_message(UiMessage::new("tui.dsh_no_previous"));
                    self.dsh_open_downlinks();
                }
            },
            TaskReply::History {
                session,
                events,
                first_seq,
                has_more,
            } => self.dsh_load_history(session, events, first_seq, has_more),
            TaskReply::OlderHistory {
                session,
                requested_before_seq,
                events,
                first_seq,
                has_more,
            } => {
                self.dsh_prepend_history(session, requested_before_seq, events, first_seq, has_more)
            }
            TaskReply::Created(session) => {
                // 收养在途：按回执 id 匹配，workspace 跟随目标会话；
                // 不匹配（/new 的新 id / 陈旧残留）清空不跟随。
                let adoption = self
                    .dsh
                    .as_mut()
                    .and_then(|dsh| dsh.pending_adoption.take());
                if let Some((pending_id, cwd)) = adoption
                    && pending_id == session
                {
                    self.dsh_set_workspace(cwd);
                }
                self.dsh_switch_session(session);
                self.flash_message(UiMessage::new("tui.dsh_created"));
            }
            TaskReply::Models(value) => {
                if let Some(dsh) = self.dsh.as_mut() {
                    dsh.fold_model_catalog(&value);
                }
                match crate::tui::model_editor::dsh_model_data_from(&value) {
                    Some(data) => {
                        self.picker = Some(ModelPicker::new_dsh(data));
                        self.flash_message(UiMessage::new("tui.dsh_select_model"));
                    }
                    None => self.flash_message(UiMessage::new("tui.dsh_no_models")),
                }
            }
            TaskReply::ModelNames(value) => {
                // 启动 prime 回执：只折名字索引与 current 校正（标签升
                // 级为展示名），不开 picker、无 flash——装饰性获取。
                if let Some(dsh) = self.dsh.as_mut() {
                    dsh.fold_model_catalog(&value);
                }
            }
            TaskReply::Selected {
                provider,
                model,
                effort,
            } => {
                if let Some(dsh) = self.dsh.as_mut() {
                    dsh.set_model_ids(&provider, &model);
                    dsh.current_effort = effort;
                }
                self.flash_message(UiMessage::new("tui.dsh_model_selected"));
            }
            TaskReply::Status(message) => self.flash_status(message),
            TaskReply::Failed(message) => {
                // create 收养失败（如 session-conflict）在此落：停留原会话。
                // 装载在途失败：解除暂存态并补放 live 帧（fail-soft——
                // 宁可缺历史页 + 报错，不让 loading 悬挂，审计 P2-1）。
                self.dsh_abort_history_loading();
                self.flash_message(
                    UiMessage::new("tui.message_error_value").arg("message", (message).to_string()),
                );
                // 启动链 fail-soft：Restore/History 失败时流尚未打开，
                // 照常开流（HTTP 一次失败不代表 WS 不可用）；开不了则
                // 由其错误路径转入重连机制，不再永久停在 restoring。
                self.dsh_open_downlinks();
            }
            TaskReply::ReconnectFailed(message) => self.dsh_reconnect_failed(message),
            TaskReply::Reconnected { .. } => {
                unreachable!("worker reroutes Reconnected to DshEvent")
            }
        }
    }

    /// 历史装载（首次整页重建 + 投影 fold；间隙补齐只追加未见事件）。
    /// 装载阶段由 `history_loading` 显式表达（审计 P1-1）：切换/启动
    /// 的整页回执必走重建支；期间暂存的 live 帧在重建后统一补放
    /// （先到 live 帧后到回执的竞态不再依赖「视图是否为空」猜测）。
    fn handle_dsh_frame(&mut self, generation: u64, frame: DshFrame) {
        // 代际过滤（审计 P2-2）：只接受当前代际的帧——旧泵的迟到帧
        // 一概作废（重复流不再能造成文本重复/计数扰动）。
        if let Some(dsh) = self.dsh.as_ref()
            && dsh.generation != generation
        {
            return;
        }
        match frame {
            DshFrame::Subscribed {
                session_id,
                last_seq,
            } => {
                if let Some(dsh) = self.dsh.as_mut()
                    && dsh.current_session.as_deref() == Some(session_id.as_str())
                {
                    dsh.transcript.baseline(last_seq);
                }
            }
            DshFrame::SessionEvent { session_id, event } => {
                self.dsh_apply_session_event(session_id, event);
            }
            DshFrame::ApprovalRequested {
                rpc_id,
                session_id,
                approval_id,
                tool_name,
                call_id,
                reason,
            } => {
                // 只认当前会话的审批（审计 P1-2）：/resume 后宿主同时
                // attached 多个会话，后台会话的工具审批不得弹进当前
                // 视图——更不能被当前用户代答。留在宿主侧待其他客户端
                // 或切回该会话时处理。
                if self
                    .dsh
                    .as_ref()
                    .is_some_and(|dsh| dsh.current_session.as_deref() == Some(session_id.as_str()))
                {
                    self.dsh_open_approval(
                        rpc_id,
                        session_id,
                        approval_id,
                        tool_name,
                        call_id,
                        reason,
                    )
                }
            }
            DshFrame::ApprovalResolved {
                session_id,
                approval_id,
                ..
            } => {
                // 精确关联（审计 P1-2）：会话 + approvalId 双匹配才关框；
                // 别的会话/别的审批的落定不许动当前弹框。
                let mine = self.dsh.as_ref().is_some_and(|dsh| {
                    dsh.pending_approval.as_ref().is_some_and(|pending| {
                        pending.session_id == session_id && pending.approval_id == approval_id
                    })
                });
                if mine {
                    if let Some(dsh) = self.dsh.as_mut() {
                        dsh.pending_approval = None;
                    }
                    self.pending_permission = None;
                }
            }
            DshFrame::QuestionRequested {
                rpc_id,
                session_id,
                questions,
            } => {
                // 同审批：只认当前会话的问答。
                if self
                    .dsh
                    .as_ref()
                    .is_some_and(|dsh| dsh.current_session.as_deref() == Some(session_id.as_str()))
                {
                    self.dsh_open_question(rpc_id, session_id, questions)
                }
            }
            DshFrame::QuestionResolved {
                session_id, rpc_id, ..
            } => {
                // 精确关联（审计 P1-2）：会话 + rpcId 双匹配才清问答态。
                let mine = self.dsh.as_ref().is_some_and(|dsh| {
                    dsh.pending_question.as_ref().is_some_and(|pending| {
                        pending.session_id == session_id && pending.rpc_id == rpc_id
                    })
                });
                if mine {
                    if let Some(dsh) = self.dsh.as_mut() {
                        dsh.pending_question = None;
                    }
                    self.pending_ask_user = None;
                }
            }
            DshFrame::Queue { session_id, items } => {
                // §3：steering 计数校正——宿主队列里 placement ==
                // "steering" 的条目数是权威值，本地回显只多不少时修剪。
                let steering_count = items
                    .as_array()
                    .map(|items| {
                        items
                            .iter()
                            .filter(|item| {
                                item.get("placement").and_then(Value::as_str) == Some("steering")
                            })
                            .count()
                    })
                    .unwrap_or(0);
                let mine = self
                    .dsh
                    .as_ref()
                    .is_some_and(|dsh| dsh.current_session.as_deref() == Some(session_id.as_str()));
                if mine {
                    // 逐条弹出（discard 是全清语义——run 终态专用）；
                    // 文本弃置：宿主已权威收编/丢弃该队列项。
                    while self.conversation.pending_steering_count() > steering_count {
                        self.conversation.recall_pending_steering();
                    }
                }
            }
            DshFrame::SessionStatus {
                session_id,
                running,
            } => {
                // host 帧面（辅助源）：归约冲突以 turn 帧为准，故只在
                // 无冲突风险时同步（直接赋值，turn 帧随到随覆盖）。
                if let Some(dsh) = self.dsh.as_ref()
                    && dsh.current_session.as_deref() == Some(session_id.as_str())
                {
                    self.running = running;
                }
            }
            DshFrame::SessionAdded { .. } | DshFrame::SessionRemoved { .. } => {}
            DshFrame::StreamError { message, retryable } => {
                self.handle_dsh_stream_error(message, retryable);
            }
            DshFrame::Unknown { .. } => {}
        }
    }

    /// Gateway 流错误的唯一 UI 归口：暂态重连，契约/请求错误停住。
    fn handle_dsh_stream_error(&mut self, message: String, retryable: bool) {
        let mut flash = None;
        if let Some(dsh) = self.dsh.as_mut()
            && dsh.connected
        {
            dsh.connected = false;
            dsh.reconnect_at = retryable.then(|| Instant::now() + DSH_RECONNECT_INTERVAL);
            let suffix = UiMessage::new(if retryable {
                "tui.dsh_reconnecting"
            } else {
                "tui.dsh_restart_hint"
            });
            dsh.banner = Some(
                UiMessage::new("tui.dsh_stream_banner")
                    .arg("message", message)
                    .arg_message("suffix", suffix.clone())
                    .into(),
            );
            flash = Some(UiMessage::new("tui.dsh_stream_status").arg_message("suffix", suffix));
        }
        if let Some(text) = flash {
            self.running = false;
            self.phases.finish();
            self.flash_status(text);
        }
    }

    fn dsh_apply_session_event(&mut self, session_id: String, event: SessionEvent) {
        let Some(dsh) = self.dsh.as_mut() else {
            return;
        };
        if dsh.current_session.as_deref() != Some(session_id.as_str()) {
            return;
        }
        if dsh.history_loading {
            // 整页装载在途（审计 P1-1 竞态腿）：live 帧先暂存——与整页
            // 重建交错应用会造成重复/错序（历史页快照可能不含该帧，
            // 重建又会把已应用的冲掉）。回执到达后统一补放。
            dsh.staged_events.push(event);
            return;
        }
        self.dsh_reduce_session_event(&session_id, event);
    }

    /// 单条会话事件的完整归约（session 归属与暂存Redirect由调用方完成）。
    fn dsh_reduce_session_event(&mut self, session_id: &str, event: SessionEvent) {
        if self.dsh.is_none() {
            return;
        }
        if dsh_event_produced_output(&event) {
            self.p1.early_abort.mark_output();
        }
        let (ring_bell, early_abort_restore) = self.dsh_reduce_event_metadata(session_id, &event);
        self.dsh_reduce_event_phase_and_transcript(&event);
        if let Some(was_cancel) = early_abort_restore {
            self.restore_early_aborted_prompt(was_cancel);
        }
        if ring_bell {
            self.notify_completion();
        }
    }

    fn dsh_reduce_event_metadata(
        &mut self,
        session_id: &str,
        event: &SessionEvent,
    ) -> (bool, Option<bool>) {
        let Some(dsh) = self.dsh.as_mut() else {
            return (false, None);
        };
        let mut ring_bell = false;
        let mut early_abort_restore = None;
        if event_vocabulary_violation(session_id, event).is_some() {
            dsh.unknown_events += 1;
        }
        if dsh.transcript.gap_before(event).is_some() {
            dsh.send_task(DshTask::History {
                session: session_id.to_owned(),
            });
        }
        match event.event_type.as_str() {
            "session/title" => {
                if let Some(title) = event.data.get("title").and_then(Value::as_str) {
                    self.session_title = Some(title.to_owned());
                }
            }
            "turn/start" => {
                self.running = true;
                self.phases.model_requested();
                dsh.pending_round_start = event
                    .data
                    .get("turn")
                    .and_then(Value::as_u64)
                    .filter(|turn| *turn != 0)
                    .map(|turn| (turn, event.time));
            }
            "turn/end" => {
                self.running = false;
                self.phases.finish();
                dsh.pending_round_start = None;
                let was_user_cancel = std::mem::take(&mut self.cancel_requested);
                let kind = event
                    .data
                    .get("reason")
                    .and_then(|reason| reason.get("kind"))
                    .and_then(Value::as_str);
                if kind == Some("aborted") {
                    early_abort_restore = Some(was_user_cancel);
                } else {
                    self.p1.early_abort.clear();
                    ring_bell = true;
                }
            }
            "sandbox/mode" => {
                if let Some(mode) = event.data.get("mode").and_then(Value::as_str) {
                    dsh.preset = Some(mode.to_owned());
                }
            }
            "request/context" => dsh.apply_request_context(event),
            "request/header" => dsh.apply_request_header(event),
            _ => {}
        }
        (ring_bell, early_abort_restore)
    }

    fn dsh_reduce_event_phase_and_transcript(&mut self, event: &SessionEvent) {
        let Some(dsh) = self.dsh.as_mut() else {
            return;
        };
        match event.event_type.as_str() {
            "assistant/chunk" => {
                match event
                    .data
                    .get("chunk")
                    .and_then(|chunk| chunk.get("type"))
                    .and_then(Value::as_str)
                {
                    Some("text-delta") => self.phases.advance(Phase::Responding),
                    Some("reasoning-delta") => self.phases.advance(Phase::Thinking),
                    _ => {}
                }
            }
            "tool/call" => self.phases.advance(Phase::ExecutingTools),
            _ => {}
        }
        if event.event_type == "assistant/message"
            && let Some(usage) = event.data.get("usage")
        {
            dsh.usage.observe(usage);
        }
        if event.event_type != "session/title" {
            dsh.transcript.apply(&mut self.conversation, event);
        }
        if matches!(event.event_type.as_str(), "turn/start" | "user/message")
            && let Some((turn, started)) = dsh.pending_round_start
        {
            if self.conversation.begin_live_replay_round(turn) {
                if let Ok(started) = u64::try_from(started) {
                    self.conversation.set_live_host_started(started);
                }
                dsh.pending_round_start = None;
            } else if event.event_type == "user/message" {
                dsh.pending_round_start = None;
            }
        }
        if matches!(
            event.event_type.as_str(),
            "assistant/chunk" | "assistant/message" | "tool/call"
        ) {
            dsh.pending_round_start = None;
        }
        if event.event_type == "turn/end" {
            self.conversation.finish_live_round();
        }
    }

    // ---- 审批/问答弹框（既有类型 + 通道桥接，INV-U9） ----

    #[allow(clippy::too_many_arguments)]
    fn dsh_open_approval(
        &mut self,
        rpc_id: String,
        session_id: String,
        approval_id: String,
        tool_name: String,
        call_id: Option<String>,
        reason: Option<String>,
    ) {
        let Some(dsh) = self.dsh.as_mut() else {
            return;
        };
        if dsh.pending_approval.is_some() || self.pending_permission.is_some() {
            return;
        }
        // §2.5 字段映射（core 拥有契约：from_host_approval——effect 归
        // Write、arguments 空）；escalations 空 = w/f 升级键不可达。
        let (decision_tx, decision_rx) = mpsc::channel();
        let request = PermissionRequest::from_host_approval(
            tool_name,
            reason.unwrap_or_default(),
            call_id.unwrap_or_default(),
        );
        self.p1.early_abort.mark_output();
        self.pending_permission = Some(PendingPermission {
            request,
            decision_tx,
            argument_scroll: 0,
            argument_page_size: 0,
            argument_line_count: 0,
            reviewed_through: 0,
            reviewed_to_end: true,
            escalations: Vec::new(),
            rpc_id: None,
            fullscreen: false,
            allow_reject_reason: false,
            reject_input: None,
            review_width: None,
        });
        dsh.pending_approval = Some(DshPendingApproval {
            rpc_id,
            session_id,
            approval_id,
            decision_rx,
        });
        self.phases.finish();
        self.notify();
        self.flash_message(UiMessage::new("tui.dsh_approval"));
    }

    fn dsh_open_question(&mut self, rpc_id: String, session_id: String, questions: Value) {
        let questions = questions.as_array().cloned().unwrap_or_default();
        if questions.is_empty() {
            return;
        }
        let Some(dsh) = self.dsh.as_mut() else {
            return;
        };
        if dsh.pending_question.is_some() || self.pending_ask_user.is_some() {
            return;
        }
        let first = questions[0].clone();
        self.p1.early_abort.mark_output();
        let (answer_tx, answer_rx) = mpsc::channel();
        self.pending_ask_user = Some(dsh_ask_dialog(first, 0, questions.len(), answer_tx));
        dsh.pending_question = Some(DshPendingQuestion {
            rpc_id,
            session_id,
            questions,
            index: 0,
            answers: Vec::new(),
            answer_rx,
        });
        self.phases.finish();
        self.notify();
        self.flash_message(UiMessage::new("tui.dsh_question"));
    }

    /// /resume 的 dsh 数据源（§2.5 返工终版）：数据面（INV-D6
    /// fail-soft）缺席 → API 兜底（D-1 行为：Restore 切最近活跃）。
    /// 分组与打开定位（当前工作区组；无活跃会话→最近活跃组）由
    /// picker 构造器内部完成。
    fn dsh_open_resume_picker(&mut self, current: Option<String>) {
        let home = crate::dsh::files::dsh_home().unwrap_or_default();
        let rows = crate::dsh::files::read_sessions(&home);
        let Some(dsh) = self.dsh.as_ref() else {
            return;
        };
        match rows {
            Some(rows) if !rows.is_empty() => {
                self.session_picker = Some(SessionPicker::new_dsh(rows, current));
            }
            _ => {
                let prefer = crate::dsh::last_session::read_last_session_at(&self.dsh_memory_path);
                dsh.send_task(DshTask::Restore { prefer });
                self.flash_message(UiMessage::new("tui.dsh_listing"));
            }
        }
    }

    /// §2.6 七步切换的第②步：create 收养式（§0-1 负责人拍板）——
    /// `session.create { sessionId, cwd: 目标 workspace_path }`（web
    /// 客户端切换同款协议；ensureSession 校验 cwd 必须等于目标会话
    /// 记录的 cwd，api-proxy.ts:1587）。③-⑦由 Created 回执
    ///（dsh_switch_session）落地——workspace 经 pending_adoption 按
    /// 回执 id 匹配跟随；失败（session-conflict 等）→ Failed 回执
    /// flash，停留原会话、workspace 不动。
    pub(super) fn dsh_adopt_session(&mut self, row: crate::tui::session_picker::DshResumeRow) {
        let Some(dsh) = self.dsh.as_mut() else {
            return;
        };
        dsh.pending_adoption = Some((row.session_id.clone(), row.workspace_path.clone()));
        dsh.send_task(DshTask::Create {
            session_id: Some(row.session_id),
            cwd: Some(row.workspace_path),
        });
        self.flash_message(UiMessage::new("tui.dsh_switch_session"));
    }

    /// 会话 workspace 落位（恢复带回 / 收养跟随）：常驻状态行改为
    /// 会话项目目录——clat dsh 是宿主的终端客户端（2026-08-24 负责
    /// 人对齐），与 clat 的本地运行目录无关；标题栏第二行读 cwd()
    /// 自然跟随。
    fn dsh_set_workspace(&mut self, cwd: String) {
        if let Some(dsh) = self.dsh.as_mut() {
            dsh.workspace = Some(cwd.clone());
        }
        self.default_status = abbreviate_home(std::path::Path::new(&cwd));
    }

    /// FIX-4/CA-04：清除会话级 workspace（`Restored` 无 cwd）——回落
    /// describe.cwd（宿主进程目录，仅作降级显示与 /new 继承）。
    fn dsh_clear_workspace(&mut self) {
        let fallback = self.dsh.as_mut().map(|dsh| {
            dsh.workspace = None;
            dsh.cwd()
        });
        if let Some(fallback) = fallback {
            self.default_status = abbreviate_home(std::path::Path::new(&fallback));
        }
    }

    // ---- 输入提交（§2.3 分流落点：actions.rs 首行判 dsh 后转此） ----

    pub(super) fn submit_dsh(&mut self, text: String) {
        if text.starts_with('/') {
            self.dispatch_dsh_command(&text);
            return;
        }
        let Some(dsh) = self.dsh.as_ref() else {
            self.flash_message(UiMessage::new("tui.dsh_connecting"));
            return;
        };
        let Some(session) = dsh.current_session.clone() else {
            self.flash_message(UiMessage::new("tui.dsh_no_session"));
            return;
        };
        let steer = self.running;
        dsh.send_task(DshTask::Prompt {
            session,
            steer,
            text: text.clone(),
        });
        if steer {
            // §2.3：running 态 Enter = steer，本地回显（session/queue 帧
            // 到达时按 steering 数修剪——advisory 语义同 local）。
            self.conversation.push_pending_steering(text);
            self.flash_message(UiMessage::new("tui.steering_progress"));
        } else {
            self.p1.early_abort.arm(text);
            self.flash_message(UiMessage::new("tui.sending_progress"));
        }
    }

    /// dsh 命令面（§2.5 终表；strip_prefix 匹配形状——命令分发不经
    /// TrustedProjectApplication，属 dsh 自有映射，架构门禁另有作用域）。
    fn dispatch_dsh_command(&mut self, input: &str) {
        let (head, args) = match input.split_once(' ') {
            Some((head, args)) => (head, args.trim()),
            None => (input, ""),
        };
        let name = head.strip_prefix('/').unwrap_or(head);
        let Some(dsh) = self.dsh.as_mut() else {
            self.flash_message(UiMessage::new("tui.dsh_connecting"));
            return;
        };
        match name {
            "quit" | "exit" => self.should_quit = true,
            "new" => {
                let cwd = dsh.cwd();
                dsh.send_task(DshTask::Create {
                    session_id: None,
                    cwd: (!cwd.is_empty()).then_some(cwd),
                });
                self.flash_message(UiMessage::new("tui.dsh_creating"));
            }
            "rename" => {
                if args.is_empty() {
                    // RenameDialog 复用（§2.5）：预填当前标题，提交走
                    // dialog 的 dsh 分支（session.rename）。
                    let prefill = self.session_title.clone().unwrap_or_default();
                    self.rename_dialog = Some(RenameDialog::new(&prefill));
                } else if let Some(session) = dsh.current_session().map(str::to_owned) {
                    dsh.send_task(DshTask::Rename {
                        session,
                        title: args.to_owned(),
                    });
                    self.session_title = Some(args.to_owned());
                    self.flash_message(UiMessage::new("tui.renaming_progress"));
                } else {
                    self.flash_message(UiMessage::new("tui.no_active"));
                }
            }
            "resume" => {
                let current = dsh.current_session().map(str::to_owned);
                self.dsh_open_resume_picker(current);
            }
            "model" => {
                let session = dsh.current_session().map(str::to_owned);
                dsh.send_task(DshTask::Models { session });
                self.flash_message(UiMessage::new("tui.loading_models_progress"));
            }
            "perm" | "permission" => {
                let current = dsh
                    .preset
                    .as_deref()
                    .and_then(PermissionMode::from_journal_value)
                    .unwrap_or_default();
                self.permission_picker = Some(
                    crate::tui::permission_picker::PermissionPicker::new_dsh(current),
                );
            }
            "clear" => {
                // 纯本地：清空会话视图（与 local /clear 语义一致，零 API）。
                self.conversation = self.discovery.reset_conversation(&[]);
                self.conversation_scroll_from_bottom = 0;
                self.pinned_question = None;
                self.conversation_has_more = false;
                self.conversation_history_loading = false;
                self.conversation_history_windowed = false;
                self.flash_message(UiMessage::new("tui.cleared_progress"));
            }
            "help" => {
                // InfoDialog(Help) 复用（§2.5）：命令清单按 dsh 表标注
                // 可用性（映射/本地 + 置灰全集不出现——弹框只列可用集）。
                self.discovery.help_commands = dsh_help_commands();
                self.info_dialog = Some(InfoDialog::new(InfoDialogKind::Help));
            }
            other => {
                // 软置灰（可发现、不可用）：/compact /mcp 永久置灰
                //（方法名未经钉靶核实，不猜协议）；/resume /model /perm
                // 由 Stage E 接管为映射命令。
                self.flash_message(
                    UiMessage::new("tui.message_value_is_not_available_in_clat_dsh_mode")
                        .arg("other", (other).to_string()),
                );
            }
        }
    }

    /// dsh 态 Esc（running）：无栈式召回（DSH 无 recall API，INV-U3
    /// 例外②）——直接取消宿主 turn。
    pub(super) fn cancel_dsh(&mut self) {
        let Some(dsh) = self.dsh.as_ref() else {
            return;
        };
        if let Some(session) = dsh.current_session.clone() {
            self.cancel_requested = true;
            dsh.send_task(DshTask::Cancel { session });
            self.flash_message(UiMessage::new("tui.cancelling_progress"));
        }
    }

    /// 主视图 Shift+Tab（档位接入 2026-08-23，与 local 的
    /// `cycle_thinking_level` 同键同义）：循环当前模型的档位——
    /// selectModel 携带 reasoningEffort 重选当前模型；落定以 Selected
    /// 回执 / request/header 事件为准（不乐观更新本地，失败不残留）。
    pub(super) fn cycle_dsh_effort(&mut self) {
        let Some(dsh) = self.dsh.as_ref() else {
            return;
        };
        let Some(session) = dsh.current_session.clone() else {
            self.flash_message(UiMessage::new("tui.no_session_progress"));
            return;
        };
        let Some(next) = dsh.next_effort() else {
            self.flash_message(UiMessage::new("tui.dsh_no_efforts"));
            return;
        };
        let (provider, model) = dsh.model_ids.clone();
        dsh.send_task(DshTask::Select {
            session,
            provider,
            model,
            effort: Some(next),
        });
        self.flash_message(UiMessage::new("tui.dsh_effort"));
    }

    /// dsh 状态栏右侧段（§2.4：Wallet 隐藏——余额是本地 MonitorService
    /// 对本地 key 的监视，与宿主模型无关；Cache/Context 按 DSH 口径；
    /// 数据缺席整段隐藏，INV-U7 不编数字）。
    pub(super) fn dsh_context(&self) -> Option<(u64, u64)> {
        let dsh = self.dsh.as_ref()?;
        Some((dsh.usage.context_current(), dsh.context_window?))
    }
    pub(crate) fn dsh_status_segments(&self) -> Vec<String> {
        let Some(dsh) = self.dsh.as_ref() else {
            return Vec::new();
        };
        let mut parts = Vec::new();
        if let Some(percent) = dsh.usage.cache_percent() {
            parts
                .push(self.locale.render(
                    &UiMessage::new("tui.cache_value").arg("cache", format!("{percent}%")),
                ));
        }
        if let Some(window) = dsh.context_window {
            parts.push(
                self.locale.render(
                    &UiMessage::new("tui.context_value")
                        .arg("current", format_tokens(dsh.usage.context_current()))
                        .arg("window", format_tokens(window)),
                ),
            );
        }
        parts
    }
}

/// 判定 DSH 会话事件是否已产出可见回复/推理/工具调用（供提前打断取回使用）。
fn dsh_event_produced_output(event: &SessionEvent) -> bool {
    match event.event_type.as_str() {
        "assistant/chunk" => event
            .data
            .get("chunk")
            .and_then(|c| c.get("text").or_else(|| c.get("delta")))
            .and_then(Value::as_str)
            .is_some_and(|s| !s.is_empty()),
        "assistant/message" | "tool/call" => true,
        _ => false,
    }
}

/// DSH 单题 → CLAT ask 弹框（多题时题面前缀 `(i/N)`；选项题
/// allow_custom=false、自由题 true——D-1 同款取舍）。
fn dsh_ask_dialog(
    question: Value,
    index: usize,
    total: usize,
    answer_tx: Sender<AskAnswer>,
) -> PendingAskUser {
    let text = question
        .get("question")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let options: Vec<crate::interaction::AskOption> = question
        .get("options")
        .and_then(Value::as_array)
        .map(|options| {
            options
                .iter()
                .map(|option| crate::interaction::AskOption {
                    label: option
                        .get("label")
                        .and_then(Value::as_str)
                        .unwrap_or("?")
                        .to_owned(),
                    description: option
                        .get("description")
                        .and_then(Value::as_str)
                        .map(str::to_owned),
                })
                .collect()
        })
        .unwrap_or_default();
    let allow_custom = options.is_empty();
    let question_text = if total > 1 {
        format!("({}/{total}) {text}", index + 1)
    } else {
        text.to_owned()
    };
    PendingAskUser {
        question: crate::interaction::AskQuestion {
            presentation: None,
            question: question_text,
            options,
            allow_custom,
        },
        answer_tx,
        selection: 0,
        custom: None,
        plan_review: None,
        scroll: 0,
        follow_selection: true,
        selected_line: None,
        fullscreen: false,
        max_scroll: 0,
        page_size: 1,
    }
}

fn negotiated_client(
    port: u16,
    era: crate::dsh::client::DshEra,
    cookie: Option<&str>,
) -> DshClient {
    let mut client = DshClient::new(port);
    if era == crate::dsh::client::DshEra::Typert {
        if let Some(cookie) = cookie {
            client = client.with_cookie(cookie);
        }
        client = client.with_typert_era();
    }
    client
}
impl App {
    fn dsh_reconnect_failed(&mut self, message: String) {
        // 重连尝试失败（审计 P1-3）：复位单飞守卫并重新排程——
        // 否则 reconnecting 永真，自动重连一次失败后永久停摆。
        if let Some(dsh) = self.dsh.as_mut() {
            dsh.reconnecting = false;
            if !dsh.connected {
                dsh.reconnect_at = Some(Instant::now() + DSH_RECONNECT_INTERVAL);
                dsh.banner = Some(
                    UiMessage::new("tui.message_reconnect_failed_value_retrying")
                        .arg("message", (message).to_string())
                        .into(),
                );
            }
        }
        self.flash_message(
            UiMessage::new("tui.message_reconnect_failed_value")
                .arg("message", (message).to_string()),
        );
    }
}

fn dsh_help_commands() -> Vec<CommandInfo> {
    vec![
        CommandInfo {
            name: "new".into(),
            aliases: Vec::new(),
            description: "start a fresh session on the host".into(),
            group: crate::command::CommandGroup::Conversation,
        },
        CommandInfo {
            name: "resume".into(),
            aliases: Vec::new(),
            description: "pick a session (grouped by workspace)".into(),
            group: crate::command::CommandGroup::Conversation,
        },
        CommandInfo {
            name: "rename".into(),
            aliases: Vec::new(),
            description: "rename the current session".into(),
            group: crate::command::CommandGroup::Conversation,
        },
        CommandInfo {
            name: "clear".into(),
            aliases: Vec::new(),
            description: "clear the local conversation view".into(),
            group: crate::command::CommandGroup::Conversation,
        },
        CommandInfo {
            name: "model".into(),
            aliases: Vec::new(),
            description: "show and switch the host's model groups".into(),
            group: crate::command::CommandGroup::Model,
        },
        CommandInfo {
            name: "perm".into(),
            aliases: vec!["permission".into()],
            description: "switch the host permission preset".into(),
            group: crate::command::CommandGroup::Safety,
        },
        CommandInfo {
            name: "quit".into(),
            aliases: vec!["exit".into()],
            description: "leave the TUI".into(),
            group: crate::command::CommandGroup::Meta,
        },
    ]
}

#[cfg(all(test, feature = "runtime-tests"))]
mod tests;
