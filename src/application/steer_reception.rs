//! 前台快模型即时接待与智能分流协调器（ephemeral，永不写入主会话 journal）。
//!
//! 职责边界：
//! - 仅在主运行活跃且用户发起「插话」（`NextStep`）时并发触发；
//! - 普通插话在安全边界交付，明确中断由运行时驱动取消；
//! - 纯文本问答/查进度（`[[HANDLED]]`）在安全完结后原子撤回队列条目，不打扰主模型；
//! - 含附件/引用/会话分享、任何报错/取消/超时或 `[[PASS]]` 一律 fail-open 立刻放行主模型。

use super::*;
use crate::event::RunEvent;
use crate::model::ModelEvent;
use crate::plugins::services::UtilityTask;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex, mpsc};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// 前台快模型决定是否拦截的硬性暂挂上限，防止快模型异常拖慢主模型。
pub(crate) const TRIAGE_HOLD_LIMIT: Duration = Duration::from_secs(3);
const MAX_HEADER_BYTES: usize = 32;
const MAX_RECENT_TOOLS: usize = 6;
const MAX_ASSISTANT_TAIL_CHARS: usize = 600;
const MAX_CONTEXT_CHARS: usize = 2400;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SteerReceptionPhase {
    Started,
    Delta,
    Completed,
    Failed,
    Cancelled,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SteerReceptionVerdict {
    Pending,
    Pass,
    Handled,
    Interrupt,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct SteerReceptionEvent {
    pub session_id: String,
    pub input_id: String,
    /// 单调递增的接待实例令牌，供前端消费端区分同消息重触发的新旧实例。
    #[serde(default)]
    pub instance_id: u64,
    pub input_text: String,
    pub phase: SteerReceptionPhase,
    pub verdict: SteerReceptionVerdict,
    pub delta: String,
    pub text: String,
    pub withdrawn: bool,
    #[serde(default)]
    pub interrupted: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
}

/// 主运行实时只读活动快照，供前台快模型回答“做到哪了”等进度问题。
#[derive(Default)]
pub(crate) struct LiveRunActivity {
    active: bool,
    session_id: Option<SessionId>,
    turn: usize,
    phase: &'static str,
    active_tool: Option<String>,
    recent_tools: VecDeque<String>,
    assistant_tail: String,
}

impl LiveRunActivity {
    pub(crate) fn begin(&mut self, session_id: SessionId) {
        self.active = true;
        self.session_id = Some(session_id);
        self.turn = 1;
        self.phase = "thinking";
        self.active_tool = None;
        self.recent_tools.clear();
        self.assistant_tail.clear();
    }

    pub(crate) fn finish(&mut self) {
        self.active = false;
        self.active_tool = None;
    }

    pub(crate) fn observe(&mut self, event: &RunEvent) {
        match event {
            RunEvent::ModelRequested { turn, .. } => {
                self.active = true;
                self.turn = *turn;
                self.phase = "thinking";
                self.active_tool = None;
            }
            RunEvent::ModelStream {
                event: ModelEvent::ReasoningDelta { .. },
                ..
            } => {
                self.phase = "thinking";
            }
            RunEvent::ModelStream {
                event: ModelEvent::TextDelta { delta },
                ..
            } => {
                self.phase = "streaming";
                append_bounded_tail(&mut self.assistant_tail, delta, MAX_ASSISTANT_TAIL_CHARS);
            }
            RunEvent::ToolRequested { call, .. } => {
                self.phase = "running_tool";
                self.active_tool = Some(call.name.clone());
            }
            RunEvent::ToolFinished { result } => {
                self.active_tool = None;
                self.phase = "thinking";
                let status = if result.is_error { "error" } else { "ok" };
                self.recent_tools
                    .push_back(format!("{}({status})", result.tool_name));
                while self.recent_tools.len() > MAX_RECENT_TOOLS {
                    self.recent_tools.pop_front();
                }
            }
            RunEvent::ModelFailover { .. } => {
                self.phase = "retrying";
            }
            RunEvent::SteeringApplied { .. } => {
                self.phase = "thinking";
            }
            RunEvent::RunCompleted { .. }
            | RunEvent::RunFailed { .. }
            | RunEvent::RunCancelled { .. } => {
                self.finish();
            }
            _ => {}
        }
    }

    pub(crate) fn format_for_session(&self, session_id: &SessionId) -> String {
        if !self.active || self.session_id.as_ref() != Some(session_id) {
            return "Primary agent is active.".to_owned();
        }
        let mut lines = vec![format!(
            "Step {} · phase: {}",
            self.turn.max(1),
            if self.phase.is_empty() {
                "working"
            } else {
                self.phase
            }
        )];
        if let Some(tool) = &self.active_tool {
            lines.push(format!("Currently running tool: {tool}"));
        }
        if !self.recent_tools.is_empty() {
            let joined = self
                .recent_tools
                .iter()
                .cloned()
                .collect::<Vec<_>>()
                .join(", ");
            lines.push(format!("Recent completed tools: {joined}"));
        }
        let tail = self.assistant_tail.trim();
        if !tail.is_empty() {
            lines.push(format!("Latest partial output from primary agent:\n{tail}"));
        }
        lines.join("\n")
    }
}

fn append_bounded_tail(target: &mut String, delta: &str, max_chars: usize) {
    if delta.is_empty() {
        return;
    }
    target.push_str(delta);
    let count = target.chars().count();
    if count > max_chars {
        let drop_chars = count - max_chars;
        if let Some((byte_idx, _)) = target.char_indices().nth(drop_chars) {
            target.drain(..byte_idx);
        }
    }
}

/// 增量解析首行路由标签，绝不向前端泄漏内部控制标签。
pub(crate) struct TriageLineParser {
    decided: Option<SteerReceptionVerdict>,
    header_buf: String,
    trim_leading_newlines: bool,
    resume_goal: bool,
}

impl TriageLineParser {
    pub(crate) fn new() -> Self {
        Self {
            decided: None,
            header_buf: String::new(),
            trim_leading_newlines: false,
            resume_goal: false,
        }
    }

    #[cfg(test)]
    pub(crate) fn verdict(&self) -> Option<SteerReceptionVerdict> {
        self.decided
    }

    pub(crate) fn push(&mut self, chunk: &str) -> (Option<SteerReceptionVerdict>, String) {
        if chunk.is_empty() {
            return (None, String::new());
        }
        if self.decided.is_some() {
            return (None, self.take_body(chunk));
        }
        self.header_buf.push_str(chunk);
        if let Some(nl) = self.header_buf.find('\n') {
            let first_line = self.header_buf[..nl].trim();
            let rest = self.header_buf[nl + 1..].to_owned();
            if nl <= MAX_HEADER_BYTES
                && let Some(verdict) = parse_routing_tag(first_line)
            {
                self.resume_goal = first_line.eq_ignore_ascii_case("[[INTERRUPT_RESUME]]");
                self.header_buf.clear();
                self.decided = Some(verdict);
                self.trim_leading_newlines = true;
                return (Some(verdict), self.take_body(&rest));
            }
            let full = std::mem::take(&mut self.header_buf);
            self.decided = Some(SteerReceptionVerdict::Pass);
            return (Some(SteerReceptionVerdict::Pass), full);
        }
        let trimmed = self.header_buf.trim();
        if !trimmed.is_empty() && !is_possible_routing_prefix(trimmed)
            || self.header_buf.len() > MAX_HEADER_BYTES
        {
            let full = std::mem::take(&mut self.header_buf);
            self.decided = Some(SteerReceptionVerdict::Pass);
            return (Some(SteerReceptionVerdict::Pass), full);
        }
        (None, String::new())
    }

    pub(crate) fn finish(&mut self) -> (SteerReceptionVerdict, String) {
        if let Some(verdict) = self.decided {
            return (verdict, String::new());
        }
        let buf = std::mem::take(&mut self.header_buf);
        if parse_routing_tag(buf.trim()).is_some() {
            // 仅返回标签而无实际正文时强制 fail-open 放行，避免空回复误撤回。
            self.decided = Some(SteerReceptionVerdict::Pass);
            return (SteerReceptionVerdict::Pass, String::new());
        }
        self.decided = Some(SteerReceptionVerdict::Pass);
        (SteerReceptionVerdict::Pass, buf)
    }

    fn take_body(&mut self, chunk: &str) -> String {
        if !self.trim_leading_newlines {
            return chunk.to_owned();
        }
        let trimmed = chunk.trim_start_matches(['\r', '\n']);
        if !trimmed.is_empty() {
            self.trim_leading_newlines = false;
        }
        trimmed.to_owned()
    }
}

fn parse_routing_tag(line: &str) -> Option<SteerReceptionVerdict> {
    if line.eq_ignore_ascii_case("[[HANDLED]]") {
        Some(SteerReceptionVerdict::Handled)
    } else if line.eq_ignore_ascii_case("[[PASS]]") {
        Some(SteerReceptionVerdict::Pass)
    } else if line.eq_ignore_ascii_case("[[INTERRUPT]]")
        || line.eq_ignore_ascii_case("[[INTERRUPT_RESUME]]")
    {
        Some(SteerReceptionVerdict::Interrupt)
    } else {
        None
    }
}

fn is_possible_routing_prefix(text: &str) -> bool {
    let upper = text.to_ascii_uppercase();
    "[[HANDLED]]".starts_with(&upper)
        || "[[PASS]]".starts_with(&upper)
        || "[[INTERRUPT]]".starts_with(&upper)
        || "[[INTERRUPT_RESUME]]".starts_with(&upper)
}

#[derive(Clone)]
struct ActiveReception {
    token: u64,
    cancel: crate::CancelToken,
}

struct InputReceptionSlot {
    latest: u64,
    live_tokens: Vec<u64>,
    active: Option<ActiveReception>,
    protected: Option<u64>,
}

/// 统一维护前台接待实例的单调令牌归属、存活实例集合、活动取消令牌与中断确认流保护表，
/// 确保旧线程的任何清理、释放或事件发射都不能影响同一消息的新接待实例，
/// 并在同一消息的全部存活实例退出后自动回收记录，避免长跑内存增长。
#[derive(Default)]
struct ReceptionState {
    next_token: u64,
    slots: HashMap<String, InputReceptionSlot>,
}

impl ReceptionState {
    fn register(&mut self, input_id: &str) -> (u64, crate::CancelToken) {
        self.next_token = self.next_token.saturating_add(1);
        let token = self.next_token;
        let cancel = crate::CancelToken::new();
        let slot = self
            .slots
            .entry(input_id.to_owned())
            .or_insert_with(|| InputReceptionSlot {
                latest: token,
                live_tokens: Vec::new(),
                active: None,
                protected: None,
            });
        slot.latest = token;
        slot.live_tokens.push(token);
        if let Some(old) = slot.active.replace(ActiveReception {
            token,
            cancel: cancel.clone(),
        }) {
            old.cancel.cancel();
        }
        if slot.protected.is_some_and(|t| t != token) {
            slot.protected = None;
        }
        (token, cancel)
    }

    fn is_active(&self, input_id: &str, token: u64) -> bool {
        self.slots
            .get(input_id)
            .and_then(|slot| slot.active.as_ref())
            .is_some_and(|entry| entry.token == token)
    }

    fn is_superseded(&self, input_id: &str, token: u64) -> bool {
        self.slots
            .get(input_id)
            .is_some_and(|slot| slot.latest != token)
    }

    fn protect_interrupt(&mut self, input_id: &str, token: u64) -> bool {
        let Some(slot) = self.slots.get_mut(input_id) else {
            return false;
        };
        if !slot
            .active
            .as_ref()
            .is_some_and(|entry| entry.token == token)
        {
            return false;
        }
        slot.protected = Some(token);
        true
    }

    fn finish(&mut self, input_id: &str, token: u64) {
        let remove = if let Some(slot) = self.slots.get_mut(input_id) {
            if slot
                .active
                .as_ref()
                .is_some_and(|entry| entry.token == token)
            {
                slot.active = None;
            }
            if slot.protected == Some(token) {
                slot.protected = None;
            }
            slot.live_tokens.retain(|&live| live != token);
            slot.live_tokens.is_empty()
        } else {
            false
        };
        if remove {
            self.slots.remove(input_id);
        }
    }

    fn cancel_input(&mut self, input_id: &str) {
        let remove = if let Some(slot) = self.slots.get_mut(input_id) {
            slot.protected = None;
            if let Some(entry) = slot.active.take() {
                entry.cancel.cancel();
            }
            slot.live_tokens.is_empty()
        } else {
            false
        };
        if remove {
            self.slots.remove(input_id);
        }
    }

    fn cancel_for_run_end(&mut self) {
        for slot in self.slots.values_mut() {
            if slot
                .active
                .as_ref()
                .is_some_and(|entry| slot.protected != Some(entry.token))
                && let Some(entry) = slot.active.take()
            {
                entry.cancel.cancel();
            }
        }
    }

    fn cancel_all(&mut self) {
        for slot in self.slots.values_mut() {
            slot.protected = None;
            if let Some(entry) = slot.active.take() {
                entry.cancel.cancel();
            }
        }
        self.slots.retain(|_, slot| !slot.live_tokens.is_empty());
    }

    #[cfg(test)]
    fn tracked_input_count(&self) -> usize {
        self.slots.len()
    }
}

#[derive(Default)]
pub(crate) struct SteerReceptionCoordinator {
    state: Arc<Mutex<ReceptionState>>,
    workers: Mutex<Vec<JoinHandle<()>>>,
}

impl SteerReceptionCoordinator {
    pub(crate) fn cancel_input(&self, input_id: &str) {
        if let Ok(mut state) = self.state.lock() {
            state.cancel_input(input_id);
        }
    }

    /// 供 `RunWorker::finish` 在旧 run 收尾时调用：保留刚触发自动切换的确认流，其余进行中接待一律取消。
    pub(crate) fn cancel_for_run_end(&self) {
        if let Ok(mut state) = self.state.lock() {
            state.cancel_for_run_end();
        }
    }

    pub(crate) fn cancel_all(&self) {
        if let Ok(mut state) = self.state.lock() {
            state.cancel_all();
        }
    }

    pub(crate) fn close(&self) {
        self.cancel_all();
        let handles = {
            let Ok(mut workers) = self.workers.lock() else {
                return;
            };
            std::mem::take(&mut *workers)
        };
        for handle in handles {
            let _ = join_with_grace(handle, Duration::from_millis(250), "steer-reception");
        }
    }

    fn register(&self, input_id: &str) -> (u64, crate::CancelToken) {
        self.state
            .lock()
            .map(|mut state| state.register(input_id))
            .unwrap_or_else(|_| (0, crate::CancelToken::new()))
    }

    fn finish_instance(&self, input_id: &str, token: u64) {
        if let Ok(mut state) = self.state.lock() {
            state.finish(input_id, token);
        }
    }

    fn record_worker(&self, handle: JoinHandle<()>) {
        if let Ok(mut workers) = self.workers.lock() {
            workers.retain(|h| !h.is_finished());
            workers.push(handle);
        }
    }
}

enum InterruptDriver {
    Runtime {
        run: RunHandle,
        workflow: Arc<WorkflowState>,
        goal: Option<Arc<crate::goal::GoalService>>,
        goal_after_interrupt: Arc<Mutex<Option<String>>>,
    },
    #[cfg(test)]
    Test(Arc<dyn Fn() + Send + Sync>),
}

impl InterruptDriver {
    fn trigger(
        &self,
        queue: &crate::input::InputQueue,
        input_id: &str,
        version: u64,
        token: u64,
        state: &Arc<Mutex<ReceptionState>>,
        resume_goal: bool,
    ) -> bool {
        if !state
            .lock()
            .is_ok_and(|guard| guard.is_active(input_id, token))
        {
            return false;
        }
        match self {
            Self::Runtime {
                run,
                workflow,
                goal,
                goal_after_interrupt,
            } => {
                if run.is_finished() || run.steering().is_sealed() {
                    return false;
                }
                if queue
                    .interrupt_for_reception(input_id, version, token)
                    .is_err()
                {
                    return false;
                }
                if let Ok(mut guard) = state.lock() {
                    guard.protect_interrupt(input_id, token);
                }
                workflow.revoke_handoff();
                // 仅在明确停止/替换（`!resume_goal`）时清空待恢复槽位；
                // 嵌套临时打断期间 Goal 已被前次打断 disarm，必须保留既有恢复槽位。
                if let Ok(mut slot) = goal_after_interrupt.lock() {
                    if !resume_goal {
                        *slot = None;
                    } else if let Some(id) = goal
                        .as_ref()
                        .and_then(|g| g.current().ok().flatten())
                        .filter(|v| v.armed)
                        .map(|v| v.state.id)
                    {
                        *slot = Some(id);
                    }
                }
                if let Some(service) = goal {
                    service.disarm();
                }
                run.cancel();
                true
            }
            #[cfg(test)]
            Self::Test(cb) => {
                if queue
                    .interrupt_for_reception(input_id, version, token)
                    .is_err()
                {
                    return false;
                }
                if let Ok(mut guard) = state.lock() {
                    guard.protect_interrupt(input_id, token);
                }
                cb();
                true
            }
        }
    }
}

struct ReceptionJob {
    session_id: SessionId,
    input_id: String,
    version: u64,
    token: u64,
    input_text: String,
    holding: bool,
    locale: crate::i18n::Locale,
    prompt: String,
    utility: Arc<crate::plugins::UtilityRuntime>,
    config: crate::ModelConfig,
    credentials: crate::ProviderCredentials,
    queue: crate::input::InputQueue,
    subscribers: Arc<Mutex<Vec<mpsc::Sender<ApplicationEvent>>>>,
    state: Arc<Mutex<ReceptionState>>,
    interrupt_driver: Option<InterruptDriver>,
    cancel: crate::CancelToken,
    finished: bool,
}

impl Drop for ReceptionJob {
    fn drop(&mut self) {
        if !self.finished
            && let Ok(mut state) = self.state.lock()
        {
            state.finish(&self.input_id, self.token);
        }
    }
}

struct ReceptionEventFields {
    phase: SteerReceptionPhase,
    verdict: SteerReceptionVerdict,
    delta: String,
    text: String,
    withdrawn: bool,
    interrupted: bool,
    model: Option<String>,
}

impl ReceptionEventFields {
    fn completed(
        verdict: SteerReceptionVerdict,
        text: &str,
        withdrawn: bool,
        interrupted: bool,
        model: String,
    ) -> Self {
        Self {
            phase: SteerReceptionPhase::Completed,
            verdict,
            delta: String::new(),
            text: text.to_owned(),
            withdrawn,
            interrupted,
            model: Some(model),
        }
    }
}

impl ReceptionJob {
    fn make_event(&self, fields: ReceptionEventFields) -> SteerReceptionEvent {
        SteerReceptionEvent {
            session_id: self.session_id.as_str().to_owned(),
            input_id: self.input_id.clone(),
            instance_id: self.token,
            input_text: self.input_text.clone(),
            phase: fields.phase,
            verdict: fields.verdict,
            delta: fields.delta,
            text: fields.text,
            withdrawn: fields.withdrawn,
            interrupted: fields.interrupted,
            model: fields.model,
        }
    }

    /// 持 state 锁原子校验实例有效性并写入订阅通道，杜绝检查与广播之间的 TOCTOU 竞态。
    /// 锁序恒为 `state -> subscribers`，而 `broadcast_to` 仅执行非阻塞 `mpsc::Sender::send`。
    fn emit(&self, fields: ReceptionEventFields) {
        let Ok(state) = self.state.lock() else {
            return;
        };
        if state.is_superseded(&self.input_id, self.token) {
            return;
        }
        emit_reception(&self.subscribers, self.make_event(fields));
    }

    /// 持 state 锁原子完成终态过期判定、实例回收与事件广播，确保已过期旧线程绝不覆写新实例。
    fn finish_and_emit(&mut self, fields: ReceptionEventFields) {
        self.finished = true;
        let Ok(mut state) = self.state.lock() else {
            return;
        };
        let superseded = state.is_superseded(&self.input_id, self.token);
        state.finish(&self.input_id, self.token);
        if !superseded {
            emit_reception(&self.subscribers, self.make_event(fields));
        }
    }

    fn apply_decided_verdict(
        &self,
        raw: SteerReceptionVerdict,
        resume_goal: bool,
        hold_released: &mut bool,
        interrupted: &mut bool,
    ) -> SteerReceptionVerdict {
        match raw {
            SteerReceptionVerdict::Handled if self.holding => SteerReceptionVerdict::Handled,
            SteerReceptionVerdict::Interrupt => {
                let switched = !*interrupted
                    && self.interrupt_driver.as_ref().is_some_and(|driver| {
                        driver.trigger(
                            &self.queue,
                            &self.input_id,
                            self.version,
                            self.token,
                            &self.state,
                            resume_goal,
                        )
                    });
                if switched {
                    *interrupted = true;
                    *hold_released = true;
                    SteerReceptionVerdict::Interrupt
                } else {
                    if !*hold_released {
                        self.queue
                            .release_reception_hold_for(&self.input_id, self.token);
                        *hold_released = true;
                    }
                    SteerReceptionVerdict::Pass
                }
            }
            _ => {
                if !*hold_released {
                    self.queue
                        .release_reception_hold_for(&self.input_id, self.token);
                    *hold_released = true;
                }
                SteerReceptionVerdict::Pass
            }
        }
    }
}

fn run_reception_job(job: ReceptionJob) {
    let initial_verdict = if job.holding {
        SteerReceptionVerdict::Pending
    } else {
        SteerReceptionVerdict::Pass
    };
    job.emit(ReceptionEventFields {
        phase: SteerReceptionPhase::Started,
        verdict: initial_verdict,
        delta: String::new(),
        text: String::new(),
        withdrawn: false,
        interrupted: false,
        model: None,
    });

    let mut stream = ReceptionStream {
        parser: TriageLineParser::new(),
        text: String::new(),
        verdict: initial_verdict,
        released: !job.holding,
        interrupted: false,
        rejected: false,
        prefix: String::new(),
    };
    let result = job.utility.generate_stream(
        UtilityTask::SteerReception { locale: job.locale },
        &job.config,
        &job.credentials,
        &job.prompt,
        &job.cancel,
        &mut |chunk| stream.push(&job, chunk),
    );
    let (_, tail) = stream.parser.finish();
    if !stream.rejected && !tail.trim_start().starts_with("[[") {
        stream.text.push_str(&tail);
    }
    finish_reception_job(
        job,
        result,
        stream.verdict,
        stream.released,
        stream.interrupted,
        stream.text,
    );
}

struct ReceptionStream {
    parser: TriageLineParser,
    text: String,
    verdict: SteerReceptionVerdict,
    released: bool,
    interrupted: bool,
    rejected: bool,
    prefix: String,
}

impl ReceptionStream {
    fn push(&mut self, job: &ReceptionJob, chunk: &str) {
        if job.cancel.is_cancelled() || self.rejected {
            return;
        }
        let (decision, mut body) = self.parser.push(chunk);
        if let Some(tag) = decision
            && tag != SteerReceptionVerdict::Interrupt
        {
            self.verdict =
                job.apply_decided_verdict(tag, false, &mut self.released, &mut self.interrupted);
        }
        if body.is_empty() {
            return;
        }
        // A tag alone cannot cancel a run. Do not relay a second header
        // or a confirmation for an interruption that lost admission.
        if self.text.is_empty() {
            self.prefix.push_str(&body);
            let prefix = self.prefix.trim_start();
            if prefix.is_empty() || prefix == "[" {
                return;
            }
            if prefix.starts_with("[[") {
                self.rejected = true;
                return;
            }
            body = std::mem::take(&mut self.prefix);
            if self.parser.decided == Some(SteerReceptionVerdict::Interrupt) {
                self.verdict = job.apply_decided_verdict(
                    SteerReceptionVerdict::Interrupt,
                    self.parser.resume_goal,
                    &mut self.released,
                    &mut self.interrupted,
                );
                if !self.interrupted {
                    self.rejected = true;
                    return;
                }
            }
        }
        self.text.push_str(&body);
        job.emit(ReceptionEventFields {
            phase: SteerReceptionPhase::Delta,
            verdict: self.verdict,
            delta: body,
            text: String::new(),
            withdrawn: false,
            interrupted: self.interrupted,
            model: None,
        });
    }
}

fn resolve_reception_outcome(
    job: &ReceptionJob,
    result: Result<
        crate::plugins::services::UtilityOutput,
        crate::plugins::services::UtilityFailure,
    >,
    verdict: SteerReceptionVerdict,
    hold_released: bool,
    interrupted: bool,
    cleaned: &str,
) -> ReceptionEventFields {
    if let Ok(output) = result
        && !job.cancel.is_cancelled()
        && !cleaned.is_empty()
    {
        if interrupted {
            return ReceptionEventFields::completed(
                SteerReceptionVerdict::Interrupt,
                cleaned,
                false,
                true,
                output.model,
            );
        }
        if verdict == SteerReceptionVerdict::Handled
            && job.holding
            && !hold_released
            && job
                .queue
                .withdraw_handled_for(&job.input_id, job.version, job.token)
                .is_some()
        {
            return ReceptionEventFields::completed(
                SteerReceptionVerdict::Handled,
                cleaned,
                true,
                false,
                output.model,
            );
        }
        if !hold_released {
            job.queue
                .release_reception_hold_for(&job.input_id, job.token);
        }
        return ReceptionEventFields::completed(
            SteerReceptionVerdict::Pass,
            cleaned,
            false,
            false,
            output.model,
        );
    }
    if !hold_released {
        job.queue
            .release_reception_hold_for(&job.input_id, job.token);
    }
    ReceptionEventFields {
        phase: if job.cancel.is_cancelled() {
            SteerReceptionPhase::Cancelled
        } else {
            SteerReceptionPhase::Failed
        },
        verdict: if interrupted {
            SteerReceptionVerdict::Interrupt
        } else {
            SteerReceptionVerdict::Pass
        },
        delta: String::new(),
        text: String::new(),
        withdrawn: false,
        interrupted,
        model: None,
    }
}

fn finish_reception_job(
    mut job: ReceptionJob,
    result: Result<
        crate::plugins::services::UtilityOutput,
        crate::plugins::services::UtilityFailure,
    >,
    verdict: SteerReceptionVerdict,
    hold_released: bool,
    interrupted: bool,
    accumulated: String,
) {
    let cleaned = accumulated.trim().to_owned();
    let fields =
        resolve_reception_outcome(&job, result, verdict, hold_released, interrupted, &cleaned);
    job.finish_and_emit(fields);
}

fn emit_reception(
    subscribers: &Arc<Mutex<Vec<mpsc::Sender<ApplicationEvent>>>>,
    event: SteerReceptionEvent,
) {
    broadcast_to(subscribers, ApplicationEvent::SteerReception(event));
}

fn build_reception_prompt(
    live_status: &str,
    todo_summary: Option<&str>,
    recent_conversation: &str,
    interjection: &str,
    allow_withdraw: bool,
) -> String {
    serde_json::json!({
        "live_status":live_status,
        "task_checklist":todo_summary,
        "recent_conversation":recent_conversation,
        "allow_handled":allow_withdraw,
        "new_interjection":interjection,
    })
    .to_string()
}

impl TrustedProjectApplication {
    pub(crate) fn cancel_steer_reception(&self, input_id: &str) {
        self.steer_receptions.cancel_input(input_id);
        self.transient_inputs.queue.release_reception_hold(input_id);
    }

    pub(crate) fn cancel_steer_receptions(&self) {
        self.steer_receptions.cancel_all();
        self.transient_inputs.queue.release_all_reception_holds();
    }

    /// 触发前台快模型即时接待 + 智能分流（仅在主运行活跃且目标插话已处于 `NextStep` 时生效）。
    /// 返回 `true` 表示已成功启动异步接待线程；开关关闭/无辅助模型/非运行态静默返回 `false`。
    pub fn trigger_steer_reception(
        &self,
        input_id: &str,
        locale: Option<crate::i18n::Locale>,
    ) -> bool {
        let Some(job) = self.prepare_reception_job(input_id, locale) else {
            return false;
        };
        let token = job.token;
        match std::thread::Builder::new()
            .name("clat-steer-reception".into())
            .spawn(move || run_reception_job(job))
        {
            Ok(worker) => {
                self.steer_receptions.record_worker(worker);
                true
            }
            Err(_) => {
                self.steer_receptions.finish_instance(input_id, token);
                self.transient_inputs
                    .queue
                    .release_reception_hold_for(input_id, token);
                false
            }
        }
    }

    fn prepare_reception_job(
        &self,
        input_id: &str,
        locale: Option<crate::i18n::Locale>,
    ) -> Option<ReceptionJob> {
        let handle = self.selected_run()?;
        if handle.is_finished() || handle.steering().is_sealed() {
            return None;
        }
        let session_id = handle.session_id()?.clone();
        let utility = self.utility_service().ok()?;
        let resolved_locale = locale
            .or_else(|| self.transient_inputs.queue.entry_summary_locale(input_id))
            .unwrap_or_default();
        let task = UtilityTask::SteerReception {
            locale: resolved_locale,
        };
        if !utility.enabled(task) {
            return None;
        }
        let entry = self.transient_inputs.queue.entry_snapshot(input_id)?;
        if entry.phase != "queued"
            || entry.placement != crate::input::InputPlacement::NextStep
            || entry.text.trim().is_empty()
        {
            return None;
        }
        let (config, credentials) = self.model_state().ok()?;
        let (token, cancel) = self.steer_receptions.register(&entry.id);
        let Some(holding) = self.transient_inputs.queue.bind_reception_hold(
            &entry.id,
            entry.version,
            token,
            Instant::now() + TRIAGE_HOLD_LIMIT,
        ) else {
            self.steer_receptions.finish_instance(&entry.id, token);
            return None;
        };
        let prompt = self.reception_prompt_for_session(&session_id, &entry.text, holding);
        let interrupt_driver = Some(InterruptDriver::Runtime {
            run: handle.clone(),
            workflow: Arc::clone(&self.workflow),
            goal: self.goal.clone(),
            goal_after_interrupt: Arc::clone(&self.transient_inputs.goal_after_interrupt),
        });
        Some(ReceptionJob {
            session_id,
            input_id: entry.id,
            version: entry.version,
            token,
            input_text: entry.text,
            holding,
            locale: resolved_locale,
            prompt,
            utility: Arc::clone(utility),
            config,
            credentials,
            queue: self.transient_inputs.queue.clone(),
            subscribers: Arc::clone(&self.subscribers),
            state: Arc::clone(&self.steer_receptions.state),
            interrupt_driver,
            cancel,
            finished: false,
        })
    }

    fn reception_prompt_for_session(
        &self,
        session_id: &SessionId,
        interjection: &str,
        holding: bool,
    ) -> String {
        let live_status = self
            .run_activity
            .lock()
            .map(|activity| activity.format_for_session(session_id))
            .unwrap_or_else(|_| "Primary agent is active.".to_owned());
        let todo_summary = self.reception_todo_summary();
        let recent_conversation = self
            .sessions
            .reception_context(session_id, MAX_CONTEXT_CHARS)
            .unwrap_or_default();
        build_reception_prompt(
            &live_status,
            todo_summary.as_deref(),
            &recent_conversation,
            interjection,
            holding,
        )
    }

    fn reception_todo_summary(&self) -> Option<String> {
        let items = self.todo.as_ref()?.snapshot();
        if items.is_empty() {
            return None;
        }
        let lines = items
            .into_iter()
            .take(8)
            .map(|item| format!("- [{}] {}", item.status.as_str(), item.content))
            .collect::<Vec<_>>();
        Some(lines.join("\n"))
    }
}

#[cfg(test)]
pub(super) use tests::route_for_test;

#[cfg(test)]
mod tests {
    pub(in crate::application) fn route_for_test(
        app: &mut TrustedProjectApplication,
        id: &str,
        tag: &str,
    ) {
        app.set_utility_for_test(Arc::new(StubStreamUtility {
            chunks: vec![format!("{tag}\nreceived")],
            fail: false,
        }));
        run_reception_job(app.prepare_reception_job(id, None).unwrap());
    }

    use super::*;

    #[test]
    fn triage_parser_strips_handled_and_pass_headers_across_arbitrary_chunks() {
        let mut p = TriageLineParser::new();
        assert_eq!(p.push("["), (None, String::new()));
        assert_eq!(p.push("[HAN"), (None, String::new()));
        let (v, b) = p.push("DLED]\n");
        // 第一行 `[HANDLED]` 缺右括弧 → 立刻 fail-open 为 Pass 并吐出原文。
        assert_eq!(v, Some(SteerReceptionVerdict::Pass));
        assert_eq!(b, "[[HANDLED]\n");
        assert_eq!(p.verdict(), Some(SteerReceptionVerdict::Pass));
        assert_eq!(p.push("正在跑测试。"), (None, "正在跑测试。".to_owned()));

        let mut ok_handled = TriageLineParser::new();
        assert_eq!(ok_handled.push("[["), (None, String::new()));
        assert_eq!(ok_handled.push("HANDLED"), (None, String::new()));
        let (v, b) = ok_handled.push("]]\n\n主模型正在第 3 步跑单测。");
        assert_eq!(v, Some(SteerReceptionVerdict::Handled));
        assert_eq!(b, "主模型正在第 3 步跑单测。");
        assert_eq!(ok_handled.push("马上好。"), (None, "马上好。".to_owned()));
        assert_eq!(
            ok_handled.finish(),
            (SteerReceptionVerdict::Handled, String::new())
        );

        let mut ok_pass = TriageLineParser::new();
        let (v, b) = ok_pass.push("[[PASS]]\r\n收到，已排入下一步。");
        assert_eq!(v, Some(SteerReceptionVerdict::Pass));
        assert_eq!(b, "收到，已排入下一步。");

        let mut ok_interrupt = TriageLineParser::new();
        assert_eq!(ok_interrupt.push("[[INTER"), (None, String::new()));
        let (v, b) = ok_interrupt.push("RUPT]]\n收到，立刻停止并切换。");
        assert_eq!(v, Some(SteerReceptionVerdict::Interrupt));
        assert_eq!(b, "收到，立刻停止并切换。");
    }

    #[test]
    fn triage_parser_fails_open_immediately_on_untagged_or_empty_replies() {
        let mut untagged = TriageLineParser::new();
        let (v, b) = untagged.push("好的，我已收到");
        assert_eq!(v, Some(SteerReceptionVerdict::Pass));
        assert_eq!(b, "好的，我已收到");

        let mut tag_only = TriageLineParser::new();
        assert_eq!(tag_only.push("[[HANDLED]]"), (None, String::new()));
        assert_eq!(
            tag_only.finish(),
            (SteerReceptionVerdict::Pass, String::new())
        );
    }

    #[test]
    fn routing_is_chunk_invariant_and_never_confirms_a_failed_interrupt() {
        let text = "[[INTERRUPT]]\r\nstop";
        for at in 0..=text.len() {
            let (last, body) = route_case(&[&text[..at], &text[at..]], false, false);
            assert!(last.interrupted, "split {at}");
            assert_eq!(body, "stop");
        }
        for text in ["[[INTERRUPT]]", "[[INTERRUPT]]\n", "[[INTERRUPT]]\n  "] {
            assert!(!route_case(&[text], false, false).0.interrupted);
        }
        let padded = format!("{}{}", " ".repeat(MAX_HEADER_BYTES), text);
        for at in 0..=padded.len() {
            assert!(
                !route_case(&[&padded[..at], &padded[at..]], false, false)
                    .0
                    .interrupted
            );
        }
        let (last, body) = route_case(&[text], true, true);
        assert!(!last.interrupted && last.text.is_empty() && body.is_empty());
    }

    #[test]
    fn expired_reception_cannot_withdraw_or_leak_control_tags() {
        let (late, _) = route_case(&["[[HANDLED]]\nanswer"], true, false);
        assert!(!late.withdrawn);
        let (last, body) = route_case(&["[[PASS]]\n[[INTER", "RUPT]]\nstop"], false, false);
        assert!(!last.interrupted && !body.contains("[[") && !last.text.contains("[["));
    }

    fn route_case(chunks: &[&str], expired: bool, claim: bool) -> (SteerReceptionEvent, String) {
        let q = crate::input::InputQueue::default();
        q.begin_run();
        q.agent_started();
        q.enqueue_at(
            "m".into(),
            crate::message::PendingMessage::from_front_end("stop", Some("m".into()), vec![]),
            Default::default(),
            Some(1),
            crate::input::InputPlacement::NextStep,
        )
        .unwrap();
        let deadline = if expired {
            Instant::now() - Duration::from_secs(1)
        } else {
            Instant::now() + TRIAGE_HOLD_LIMIT
        };
        assert!(q.hold_for_reception("m", 1, deadline));
        if claim {
            assert!(q.claim(false).is_some());
        }
        let (mut job, rx) = make_test_job(&q, "m", "stop", true, chunks, false);
        job.interrupt_driver = Some(InterruptDriver::Test(Arc::new(|| {})));
        run_reception_job(job);
        let mut events = collect_reception_events(&rx);
        let last = events.pop().unwrap();
        (last, events.into_iter().map(|e| e.delta).collect())
    }

    struct StubStreamUtility {
        chunks: Vec<String>,
        fail: bool,
    }

    impl crate::plugins::services::UtilityModel for StubStreamUtility {
        fn enabled(&self, _task: UtilityTask) -> bool {
            true
        }

        fn generate(
            &self,
            _task: UtilityTask,
            _primary: &crate::ModelConfig,
            _primary_credentials: &crate::ProviderCredentials,
            _conversation: &str,
            _cancel: &crate::CancelToken,
        ) -> Result<crate::plugins::services::UtilityOutput, crate::plugins::services::UtilityFailure>
        {
            if self.fail {
                return Err(crate::plugins::services::UtilityFailure::RequestFailed(
                    crate::model::ModelErrorKind::Server,
                ));
            }
            Ok(crate::plugins::services::UtilityOutput {
                text: self.chunks.concat(),
                provider: "stub".into(),
                model: "stub-flash".into(),
            })
        }

        fn generate_stream(
            &self,
            _task: UtilityTask,
            _primary: &crate::ModelConfig,
            _primary_credentials: &crate::ProviderCredentials,
            _conversation: &str,
            _cancel: &crate::CancelToken,
            on_delta: &mut dyn FnMut(&str),
        ) -> Result<crate::plugins::services::UtilityOutput, crate::plugins::services::UtilityFailure>
        {
            if self.fail {
                return Err(crate::plugins::services::UtilityFailure::RequestFailed(
                    crate::model::ModelErrorKind::Server,
                ));
            }
            let mut full = String::new();
            for chunk in &self.chunks {
                full.push_str(chunk);
                on_delta(chunk);
            }
            Ok(crate::plugins::services::UtilityOutput {
                text: full,
                provider: "stub".into(),
                model: "stub-flash".into(),
            })
        }
    }

    fn make_test_job(
        queue: &crate::input::InputQueue,
        input_id: &str,
        text: &str,
        holding: bool,
        chunks: &[&str],
        fail: bool,
    ) -> (ReceptionJob, mpsc::Receiver<ApplicationEvent>) {
        let (tx, rx) = mpsc::channel();
        let subscribers = Arc::new(Mutex::new(vec![tx]));
        let utility = Arc::new(crate::plugins::conversation::utility::UtilityRuntime::new(
            Arc::new(StubStreamUtility {
                chunks: chunks.iter().map(|s| (*s).to_owned()).collect(),
                fail,
            }),
            None,
        ));
        let state = Arc::new(Mutex::new(ReceptionState::default()));
        let (token, cancel) = state.lock().unwrap().register(input_id);
        let job = ReceptionJob {
            session_id: SessionId::new("sess-test-1"),
            input_id: input_id.to_owned(),
            version: 1,
            token,
            input_text: text.to_owned(),
            holding,
            locale: crate::i18n::Locale::Simplified,
            prompt: "test prompt".into(),
            utility,
            config: crate::ModelConfig::default(),
            credentials: crate::ProviderCredentials::default(),
            queue: queue.clone(),
            subscribers,
            state,
            interrupt_driver: None,
            cancel,
            finished: false,
        };
        (job, rx)
    }

    fn collect_reception_events(rx: &mpsc::Receiver<ApplicationEvent>) -> Vec<SteerReceptionEvent> {
        rx.try_iter()
            .filter_map(|event| match event {
                ApplicationEvent::SteerReception(ev) => Some(ev),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn reception_job_handled_streams_cleanly_and_withdraws_entry_from_queue() {
        let queue = crate::input::InputQueue::default();
        queue.begin_run();
        queue.agent_started();
        queue
            .enqueue_at(
                "in-handled".into(),
                crate::message::PendingMessage::from_front_end(
                    "进度如何？",
                    Some("in-handled".into()),
                    Vec::new(),
                ),
                crate::application::InputDraft::default(),
                Some(1),
                crate::input::InputPlacement::NextStep,
            )
            .unwrap();
        assert!(
            queue.hold_for_reception("in-handled", 1, Instant::now() + Duration::from_secs(3),)
        );
        let (job, rx) = make_test_job(
            &queue,
            "in-handled",
            "进度如何？",
            true,
            &["[[HAN", "DLED]]\n", "主模型正在跑", "单测。"],
            false,
        );
        run_reception_job(job);

        let events = collect_reception_events(&rx);
        assert_eq!(events.first().unwrap().phase, SteerReceptionPhase::Started);
        for ev in &events {
            assert!(!ev.delta.contains("[[HANDLED]]"), "never leak routing tag");
            assert!(!ev.text.contains("[[HANDLED]]"), "never leak routing tag");
        }
        let last = events.last().unwrap();
        assert_eq!(last.phase, SteerReceptionPhase::Completed);
        assert_eq!(last.verdict, SteerReceptionVerdict::Handled);
        assert!(last.withdrawn);
        assert_eq!(last.text, "主模型正在跑单测。");
        assert!(
            queue.claim(false).is_none(),
            "handled interjection must be withdrawn so primary model stays undisturbed"
        );
    }

    #[test]
    fn reception_job_pass_and_attachment_override_keep_entry_for_primary_model() {
        let queue = crate::input::InputQueue::default();
        queue.begin_run();
        queue.agent_started();
        queue
            .enqueue_at(
                "in-pass".into(),
                crate::message::PendingMessage::from_front_end(
                    "顺便改一下错误提示",
                    Some("in-pass".into()),
                    Vec::new(),
                ),
                crate::application::InputDraft::default(),
                Some(1),
                crate::input::InputPlacement::NextStep,
            )
            .unwrap();
        assert!(queue.hold_for_reception("in-pass", 1, Instant::now() + Duration::from_secs(3),));
        let (job, rx) = make_test_job(
            &queue,
            "in-pass",
            "顺便改一下错误提示",
            true,
            &["[[PASS]]\n", "收到，已排入主模型下一步。"],
            false,
        );
        run_reception_job(job);
        let events = collect_reception_events(&rx);
        let last = events.last().unwrap();
        assert_eq!(last.phase, SteerReceptionPhase::Completed);
        assert_eq!(last.verdict, SteerReceptionVerdict::Pass);
        assert!(!last.withdrawn);
        assert_eq!(
            queue.claim(false).unwrap().client_message_id.as_deref(),
            Some("in-pass")
        );

        // INV-SR1：当 holding == false（例如含附件/引用），即使快模型误输出 [[HANDLED]] 也绝不撤回。
        let queue2 = crate::input::InputQueue::default();
        queue2.begin_run();
        queue2.agent_started();
        queue2
            .enqueue_at(
                "in-attach".into(),
                crate::message::PendingMessage::from_front_end(
                    "看下这张图",
                    Some("in-attach".into()),
                    Vec::new(),
                ),
                crate::application::InputDraft::default(),
                Some(1),
                crate::input::InputPlacement::NextStep,
            )
            .unwrap();
        let (job2, rx2) = make_test_job(
            &queue2,
            "in-attach",
            "看下这张图",
            false,
            &["[[HANDLED]]\n", "这是普通回复"],
            false,
        );
        run_reception_job(job2);
        let last2 = collect_reception_events(&rx2).pop().unwrap();
        assert_eq!(last2.verdict, SteerReceptionVerdict::Pass);
        assert!(!last2.withdrawn);
        assert_eq!(
            queue2.claim(false).unwrap().client_message_id.as_deref(),
            Some("in-attach")
        );
    }

    #[test]
    fn reception_job_failure_fails_open_and_releases_hold() {
        let queue = crate::input::InputQueue::default();
        queue.begin_run();
        queue.agent_started();
        queue
            .enqueue_at(
                "in-fail".into(),
                crate::message::PendingMessage::from_front_end(
                    "帮我改配色",
                    Some("in-fail".into()),
                    Vec::new(),
                ),
                crate::application::InputDraft::default(),
                Some(1),
                crate::input::InputPlacement::NextStep,
            )
            .unwrap();
        assert!(queue.hold_for_reception("in-fail", 1, Instant::now() + Duration::from_secs(3),));
        let (job, rx) = make_test_job(&queue, "in-fail", "帮我改配色", true, &[], true);
        run_reception_job(job);
        let last = collect_reception_events(&rx).pop().unwrap();
        assert_eq!(last.phase, SteerReceptionPhase::Failed);
        assert_eq!(last.verdict, SteerReceptionVerdict::Pass);
        assert!(!last.withdrawn);
        assert_eq!(
            queue.claim(false).unwrap().client_message_id.as_deref(),
            Some("in-fail")
        );
    }

    #[test]
    fn reception_job_interrupt_triggers_handoff_and_protects_confirmation_stream() {
        use std::sync::atomic::{AtomicBool, Ordering};

        let queue = crate::input::InputQueue::default();
        queue.begin_run();
        queue.agent_started();
        queue
            .enqueue_at(
                "in-int".into(),
                crate::message::PendingMessage::from_front_end(
                    "停一下，改用方案 B",
                    Some("in-int".into()),
                    Vec::new(),
                ),
                crate::application::InputDraft::default(),
                Some(1),
                crate::input::InputPlacement::NextStep,
            )
            .unwrap();
        let coordinator = Arc::new(SteerReceptionCoordinator::default());
        let (token, cancel) = coordinator.register("in-int");
        assert_eq!(
            queue.bind_reception_hold("in-int", 1, token, Instant::now() + Duration::from_secs(3)),
            Some(true)
        );
        let cancelled_old_run = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&cancelled_old_run);
        let coord_for_cb = Arc::clone(&coordinator);
        let (mut job, rx) = make_test_job(
            &queue,
            "in-int",
            "停一下，改用方案 B",
            true,
            &[
                "[[INTER",
                "RUPT]]\n",
                "收到，立刻停下当前步骤，",
                "直接切换到方案 B。",
            ],
            false,
        );
        job.token = token;
        job.state = Arc::clone(&coordinator.state);
        job.cancel = cancel;
        job.interrupt_driver = Some(InterruptDriver::Test(Arc::new(move || {
            flag.store(true, Ordering::SeqCst);
            // 模拟旧 run 被打断后立刻在流式确认中途收尾：protected_interrupts 必须保住这句确认流。
            coord_for_cb.cancel_for_run_end();
        })));

        run_reception_job(job);

        assert!(cancelled_old_run.load(Ordering::SeqCst));
        let snapshot = queue.snapshot();
        assert!(
            snapshot.interrupting,
            "queue must enter interrupting handoff"
        );
        assert_eq!(snapshot.items[0].phase, "interrupting");

        let events = collect_reception_events(&rx);
        for ev in &events {
            assert!(
                !ev.delta.contains("[[INTERRUPT]]"),
                "never leak routing tag"
            );
            assert!(!ev.text.contains("[[INTERRUPT]]"), "never leak routing tag");
        }
        let last = events.last().unwrap();
        assert_eq!(last.phase, SteerReceptionPhase::Completed);
        assert_eq!(last.verdict, SteerReceptionVerdict::Interrupt);
        assert!(last.interrupted);
        assert!(!last.withdrawn);
        assert_eq!(last.text, "收到，立刻停下当前步骤，直接切换到方案 B。");
    }

    #[test]
    fn expired_reception_cannot_auto_interrupt_while_manual_interrupt_still_works() {
        // 1. 超过 3 秒暂挂窗口且尚未被主循环认领：[[INTERRUPT]] 与 [[INTERRUPT_RESUME]] 均不得自动中断。
        for tag in ["[[INTERRUPT]]\nstop", "[[INTERRUPT_RESUME]]\npause"] {
            let (last, body) = route_case(&[tag], true, false);
            assert!(
                !last.interrupted,
                "expired reception must not interrupt: {tag}"
            );
            assert!(
                body.is_empty(),
                "rejected interrupt must not emit confirmation"
            );
        }
        // 2. 自动中断因超时被拒后，用户手动发起 interrupt 仍必须正常生效。
        let q = crate::input::InputQueue::default();
        q.begin_run();
        q.agent_started();
        q.enqueue_at(
            "m".into(),
            crate::message::PendingMessage::from_front_end("stop", Some("m".into()), vec![]),
            Default::default(),
            Some(1),
            crate::input::InputPlacement::NextStep,
        )
        .unwrap();
        assert!(q.hold_for_reception("m", 1, Instant::now() - Duration::from_secs(1)));
        let (mut job, rx) = make_test_job(&q, "m", "stop", true, &["[[INTERRUPT]]\nstop"], false);
        job.interrupt_driver = Some(InterruptDriver::Test(Arc::new(|| {})));
        run_reception_job(job);
        let last = collect_reception_events(&rx).pop().unwrap();
        assert!(!last.interrupted);
        assert!(!q.snapshot().interrupting);
        assert_eq!(q.snapshot().items[0].phase, "queued");
        assert!(
            q.interrupt("m", 1).is_ok(),
            "manual interrupt must remain unaffected"
        );
        assert!(q.snapshot().interrupting);

        // 3. 运行结束后（terminal）不得再由旧接待自动中断。
        let q_done = crate::input::InputQueue::default();
        q_done.begin_run();
        q_done.agent_started();
        q_done
            .enqueue_at(
                "m2".into(),
                crate::message::PendingMessage::from_front_end("stop", Some("m2".into()), vec![]),
                Default::default(),
                Some(1),
                crate::input::InputPlacement::NextStep,
            )
            .unwrap();
        assert!(q_done.hold_for_reception("m2", 1, Instant::now() + TRIAGE_HOLD_LIMIT));
        q_done.terminal();
        let (mut job_done, rx_done) =
            make_test_job(&q_done, "m2", "stop", true, &["[[INTERRUPT]]\nstop"], false);
        job_done.interrupt_driver = Some(InterruptDriver::Test(Arc::new(|| {})));
        run_reception_job(job_done);
        assert!(
            !collect_reception_events(&rx_done)
                .pop()
                .unwrap()
                .interrupted
        );
    }

    #[test]
    fn stale_reception_thread_cannot_clobber_newer_instance_for_same_input() {
        use std::sync::mpsc;

        struct GateUtility {
            entered: mpsc::Sender<()>,
            release: Mutex<Option<mpsc::Receiver<()>>>,
            chunks: Vec<String>,
        }
        impl crate::plugins::services::UtilityModel for GateUtility {
            fn enabled(&self, _: UtilityTask) -> bool {
                true
            }
            fn generate(
                &self,
                _: UtilityTask,
                _: &crate::ModelConfig,
                _: &crate::ProviderCredentials,
                _: &str,
                _: &crate::CancelToken,
            ) -> Result<
                crate::plugins::services::UtilityOutput,
                crate::plugins::services::UtilityFailure,
            > {
                unreachable!()
            }
            fn generate_stream(
                &self,
                _: UtilityTask,
                _: &crate::ModelConfig,
                _: &crate::ProviderCredentials,
                _: &str,
                _: &crate::CancelToken,
                on_delta: &mut dyn FnMut(&str),
            ) -> Result<
                crate::plugins::services::UtilityOutput,
                crate::plugins::services::UtilityFailure,
            > {
                let _ = self.entered.send(());
                if let Some(rx) = self.release.lock().unwrap().take() {
                    let _ = rx.recv_timeout(crate::test_support::HANG);
                }
                for chunk in &self.chunks {
                    on_delta(chunk);
                }
                Ok(crate::plugins::services::UtilityOutput {
                    text: self.chunks.concat(),
                    provider: "stub".into(),
                    model: "stub-flash".into(),
                })
            }
        }

        let queue = crate::input::InputQueue::default();
        queue.begin_run();
        queue.agent_started();
        queue
            .enqueue_at(
                "same-id".into(),
                crate::message::PendingMessage::from_front_end(
                    "进度如何？",
                    Some("same-id".into()),
                    Vec::new(),
                ),
                Default::default(),
                Some(1),
                crate::input::InputPlacement::NextStep,
            )
            .unwrap();
        let coord = Arc::new(SteerReceptionCoordinator::default());
        let (ev_tx, ev_rx) = mpsc::channel();
        let subscribers = Arc::new(Mutex::new(vec![ev_tx]));

        let (enter1_tx, enter1_rx) = mpsc::channel();
        let (rel1_tx, rel1_rx) = mpsc::channel();
        let (enter2_tx, enter2_rx) = mpsc::channel();
        let (rel2_tx, rel2_rx) = mpsc::channel();

        // 线程 1 注册并持锁挂起条目。
        let (token1, cancel1) = coord.register("same-id");
        assert_eq!(
            queue.bind_reception_hold("same-id", 1, token1, Instant::now() + TRIAGE_HOLD_LIMIT),
            Some(true)
        );
        let job1 = ReceptionJob {
            session_id: SessionId::new("sess-1"),
            input_id: "same-id".into(),
            version: 1,
            token: token1,
            input_text: "进度如何？".into(),
            holding: true,
            locale: crate::i18n::Locale::Simplified,
            prompt: "p1".into(),
            utility: Arc::new(crate::plugins::conversation::utility::UtilityRuntime::new(
                Arc::new(GateUtility {
                    entered: enter1_tx,
                    release: Mutex::new(Some(rel1_rx)),
                    chunks: vec!["[[PASS]]\nold".into()],
                }),
                None,
            )),
            config: crate::ModelConfig::default(),
            credentials: crate::ProviderCredentials::default(),
            queue: queue.clone(),
            subscribers: Arc::clone(&subscribers),
            state: Arc::clone(&coord.state),
            interrupt_driver: None,
            cancel: cancel1.clone(),
            finished: false,
        };
        let t1 = std::thread::spawn(move || run_reception_job(job1));
        enter1_rx.recv_timeout(crate::test_support::HANG).unwrap();

        // 同 ID、同版本重新触发线程 2：取消线程 1 并重新挂起条目。
        let (token2, cancel2) = coord.register("same-id");
        assert!(cancel1.is_cancelled());
        assert_eq!(
            queue.bind_reception_hold("same-id", 1, token2, Instant::now() + TRIAGE_HOLD_LIMIT),
            Some(true)
        );
        let job2 = ReceptionJob {
            session_id: SessionId::new("sess-1"),
            input_id: "same-id".into(),
            version: 1,
            token: token2,
            input_text: "进度如何？".into(),
            holding: true,
            locale: crate::i18n::Locale::Simplified,
            prompt: "p2".into(),
            utility: Arc::new(crate::plugins::conversation::utility::UtilityRuntime::new(
                Arc::new(GateUtility {
                    entered: enter2_tx,
                    release: Mutex::new(Some(rel2_rx)),
                    chunks: vec!["[[HANDLED]]\n新线程已完成回答。".into()],
                }),
                None,
            )),
            config: crate::ModelConfig::default(),
            credentials: crate::ProviderCredentials::default(),
            queue: queue.clone(),
            subscribers: Arc::clone(&subscribers),
            state: Arc::clone(&coord.state),
            interrupt_driver: None,
            cancel: cancel2.clone(),
            finished: false,
        };
        let t2 = std::thread::spawn(move || run_reception_job(job2));
        enter2_rx.recv_timeout(crate::test_support::HANG).unwrap();

        // 先放行旧线程 1 结束清理：不得释放线程 2 的挂起、不得删线程 2 活动记录、不得补发 Cancelled 污染前端。
        rel1_tx.send(()).unwrap();
        t1.join().unwrap();
        assert!(
            coord.state.lock().unwrap().is_active("same-id", token2),
            "old thread cleanup must preserve new thread active record"
        );

        // 放行新线程 2 完成 [[HANDLED]] 撤回。
        rel2_tx.send(()).unwrap();
        t2.join().unwrap();

        let events = collect_reception_events(&ev_rx);
        let last = events.last().unwrap();
        assert_eq!(last.instance_id, token2);
        assert!(token2 > token1 && token1 > 0);
        assert_eq!(last.phase, SteerReceptionPhase::Completed);
        assert_eq!(last.verdict, SteerReceptionVerdict::Handled);
        assert!(
            last.withdrawn,
            "old thread cleanup must not release new thread hold"
        );
        assert!(
            !events
                .iter()
                .any(|e| e.phase == SteerReceptionPhase::Cancelled),
            "superseded old thread must not emit Cancelled over new thread stream: {events:?}"
        );

        // 额外核实：新线程触发 [[INTERRUPT]] 受保护后，旧线程收尾不得清除其 protected 标记。
        let q_prot = crate::input::InputQueue::default();
        q_prot.begin_run();
        q_prot.agent_started();
        q_prot
            .enqueue_at(
                "same-int".into(),
                crate::message::PendingMessage::from_front_end(
                    "停一下",
                    Some("same-int".into()),
                    vec![],
                ),
                Default::default(),
                Some(1),
                crate::input::InputPlacement::NextStep,
            )
            .unwrap();
        let coord2 = Arc::new(SteerReceptionCoordinator::default());
        let (old_tok, old_cancel) = coord2.register("same-int");
        assert_eq!(
            q_prot.bind_reception_hold("same-int", 1, old_tok, Instant::now() + TRIAGE_HOLD_LIMIT),
            Some(true)
        );
        let (new_tok, new_cancel) = coord2.register("same-int");
        assert!(old_cancel.is_cancelled());
        assert_eq!(
            q_prot.bind_reception_hold("same-int", 1, new_tok, Instant::now() + TRIAGE_HOLD_LIMIT),
            Some(true)
        );
        assert!(
            coord2
                .state
                .lock()
                .unwrap()
                .protect_interrupt("same-int", new_tok)
        );
        // 模拟旧线程收尾清理：不得清除新线程的 protected 标记或活动令牌。
        coord2.finish_instance("same-int", old_tok);
        coord2.cancel_for_run_end();
        assert!(
            !new_cancel.is_cancelled(),
            "old thread cleanup must not strip new thread interrupt protection"
        );
    }

    #[test]
    fn stale_reception_finish_cannot_emit_after_newer_instance_registers() {
        use std::sync::mpsc;

        struct DoneGateUtility {
            ready: mpsc::Sender<()>,
            proceed: Mutex<Option<mpsc::Receiver<()>>>,
        }
        impl crate::plugins::services::UtilityModel for DoneGateUtility {
            fn enabled(&self, _: UtilityTask) -> bool {
                true
            }
            fn generate(
                &self,
                _: UtilityTask,
                _: &crate::ModelConfig,
                _: &crate::ProviderCredentials,
                _: &str,
                _: &crate::CancelToken,
            ) -> Result<
                crate::plugins::services::UtilityOutput,
                crate::plugins::services::UtilityFailure,
            > {
                unreachable!()
            }
            fn generate_stream(
                &self,
                _: UtilityTask,
                _: &crate::ModelConfig,
                _: &crate::ProviderCredentials,
                _: &str,
                _: &crate::CancelToken,
                on_delta: &mut dyn FnMut(&str),
            ) -> Result<
                crate::plugins::services::UtilityOutput,
                crate::plugins::services::UtilityFailure,
            > {
                on_delta("[[PASS]]\n旧实例回答");
                let _ = self.ready.send(());
                if let Some(rx) = self.proceed.lock().unwrap().take() {
                    let _ = rx.recv_timeout(crate::test_support::HANG);
                }
                Ok(crate::plugins::services::UtilityOutput {
                    text: "[[PASS]]\n旧实例回答".into(),
                    provider: "stub".into(),
                    model: "stub-flash".into(),
                })
            }
        }

        let queue = crate::input::InputQueue::default();
        queue.begin_run();
        queue.agent_started();
        queue
            .enqueue_at(
                "race-id".into(),
                crate::message::PendingMessage::from_front_end(
                    "进度如何？",
                    Some("race-id".into()),
                    Vec::new(),
                ),
                Default::default(),
                Some(1),
                crate::input::InputPlacement::NextStep,
            )
            .unwrap();
        let coord = Arc::new(SteerReceptionCoordinator::default());
        let (ev_tx, ev_rx) = mpsc::channel();
        let sentinel_tx = ev_tx.clone();
        let subscribers = Arc::new(Mutex::new(vec![ev_tx]));
        let (ready_tx, ready_rx) = mpsc::channel();
        let (proceed_tx, proceed_rx) = mpsc::channel();

        let (token1, cancel1) = coord.register("race-id");
        assert_eq!(
            queue.bind_reception_hold("race-id", 1, token1, Instant::now() + TRIAGE_HOLD_LIMIT),
            Some(true)
        );
        let job1 = ReceptionJob {
            session_id: SessionId::new("sess-race"),
            input_id: "race-id".into(),
            version: 1,
            token: token1,
            input_text: "进度如何？".into(),
            holding: true,
            locale: crate::i18n::Locale::Simplified,
            prompt: "p1".into(),
            utility: Arc::new(crate::plugins::conversation::utility::UtilityRuntime::new(
                Arc::new(DoneGateUtility {
                    ready: ready_tx,
                    proceed: Mutex::new(Some(proceed_rx)),
                }),
                None,
            )),
            config: crate::ModelConfig::default(),
            credentials: crate::ProviderCredentials::default(),
            queue: queue.clone(),
            subscribers: Arc::clone(&subscribers),
            state: Arc::clone(&coord.state),
            interrupt_driver: None,
            cancel: cancel1,
            finished: false,
        };
        let t1 = std::thread::spawn(move || run_reception_job(job1));
        ready_rx.recv_timeout(crate::test_support::HANG).unwrap();

        // 持住 subscribers 锁后放行旧线程进入 finish_reception_job：
        // 若旧线程在发射事件前就释放了 state 锁（TOCTOU 窗口），try_lock 会看到
        // !is_active 并立刻注册新实例 + 推送哨兵事件，随后旧线程的 Completed 将排在哨兵之后。
        let sub_guard = subscribers.lock().unwrap();
        proceed_tx.send(()).unwrap();
        let deadline = Instant::now() + Duration::from_millis(80);
        let mut registered_during_window = false;
        while Instant::now() < deadline {
            if let Ok(mut state) = coord.state.try_lock()
                && !state.is_active("race-id", token1)
            {
                let (token2, _) = state.register("race-id");
                sentinel_tx.send(ApplicationEvent::ModelsUpdated).unwrap();
                state.finish("race-id", token2);
                registered_during_window = true;
                break;
            }
            std::thread::yield_now();
        }
        drop(sub_guard);
        t1.join().unwrap();

        if !registered_during_window {
            let (token2, _) = coord.register("race-id");
            sentinel_tx.send(ApplicationEvent::ModelsUpdated).unwrap();
            coord.finish_instance("race-id", token2);
        }

        // 一旦新实例注册哨兵发出，后续绝不能再收到旧实例的任何事件。
        let mut saw_sentinel = false;
        let mut stale_after_sentinel = Vec::new();
        for ev in ev_rx.try_iter() {
            match ev {
                ApplicationEvent::ModelsUpdated => saw_sentinel = true,
                ApplicationEvent::SteerReception(ev) if saw_sentinel => {
                    stale_after_sentinel.push(ev);
                }
                _ => {}
            }
        }
        assert!(saw_sentinel);
        assert!(
            stale_after_sentinel.is_empty(),
            "old reception thread must not emit after newer registration: {stale_after_sentinel:?}"
        );
    }

    #[test]
    fn reception_state_reclaims_entries_after_exit_while_keeping_stale_guard() {
        use std::sync::mpsc;

        struct GateUtility {
            entered: mpsc::Sender<()>,
            release: Mutex<Option<mpsc::Receiver<()>>>,
            chunks: Vec<String>,
        }
        impl crate::plugins::services::UtilityModel for GateUtility {
            fn enabled(&self, _: UtilityTask) -> bool {
                true
            }
            fn generate(
                &self,
                _: UtilityTask,
                _: &crate::ModelConfig,
                _: &crate::ProviderCredentials,
                _: &str,
                _: &crate::CancelToken,
            ) -> Result<
                crate::plugins::services::UtilityOutput,
                crate::plugins::services::UtilityFailure,
            > {
                unreachable!()
            }
            fn generate_stream(
                &self,
                _: UtilityTask,
                _: &crate::ModelConfig,
                _: &crate::ProviderCredentials,
                _: &str,
                _: &crate::CancelToken,
                on_delta: &mut dyn FnMut(&str),
            ) -> Result<
                crate::plugins::services::UtilityOutput,
                crate::plugins::services::UtilityFailure,
            > {
                let _ = self.entered.send(());
                if let Some(rx) = self.release.lock().unwrap().take() {
                    let _ = rx.recv_timeout(crate::test_support::HANG);
                }
                for chunk in &self.chunks {
                    on_delta(chunk);
                }
                Ok(crate::plugins::services::UtilityOutput {
                    text: self.chunks.concat(),
                    provider: "stub".into(),
                    model: "stub-flash".into(),
                })
            }
        }

        let coord = Arc::new(SteerReceptionCoordinator::default());
        // 1. 正常完成、单条取消、全部取消并在实例退出后均必须彻底回收记录，避免长跑内存增长。
        let (t1, _) = coord.register("done-1");
        coord.finish_instance("done-1", t1);
        let (t2, c2) = coord.register("cancel-1");
        coord.cancel_input("cancel-1");
        assert!(c2.is_cancelled());
        // 未退出前仍须保留记录，退出后回收。
        assert_eq!(coord.state.lock().unwrap().tracked_input_count(), 1);
        coord.finish_instance("cancel-1", t2);
        let (t3, c3) = coord.register("cancel-all-1");
        let (t4, c4) = coord.register("cancel-all-2");
        coord.cancel_all();
        assert!(c3.is_cancelled() && c4.is_cancelled());
        assert_eq!(coord.state.lock().unwrap().tracked_input_count(), 2);
        coord.finish_instance("cancel-all-1", t3);
        coord.finish_instance("cancel-all-2", t4);
        assert_eq!(
            coord.state.lock().unwrap().tracked_input_count(),
            0,
            "all exited receptions must be reclaimed from ReceptionState"
        );

        // 2. 新线程先退出、旧线程后退出：旧线程退出前必须保留过期守卫，旧线程退出后全部回收。
        let queue = crate::input::InputQueue::default();
        queue.begin_run();
        queue.agent_started();
        queue
            .enqueue_at(
                "overlap-id".into(),
                crate::message::PendingMessage::from_front_end(
                    "查状态",
                    Some("overlap-id".into()),
                    Vec::new(),
                ),
                Default::default(),
                Some(1),
                crate::input::InputPlacement::NextStep,
            )
            .unwrap();
        let (ev_tx, ev_rx) = mpsc::channel();
        let subscribers = Arc::new(Mutex::new(vec![ev_tx]));
        let (enter_old_tx, enter_old_rx) = mpsc::channel();
        let (rel_old_tx, rel_old_rx) = mpsc::channel();

        let (old_tok, old_cancel) = coord.register("overlap-id");
        assert_eq!(
            queue.bind_reception_hold("overlap-id", 1, old_tok, Instant::now() + TRIAGE_HOLD_LIMIT),
            Some(true)
        );
        let old_job = ReceptionJob {
            session_id: SessionId::new("sess-mem"),
            input_id: "overlap-id".into(),
            version: 1,
            token: old_tok,
            input_text: "查状态".into(),
            holding: true,
            locale: crate::i18n::Locale::Simplified,
            prompt: "old".into(),
            utility: Arc::new(crate::plugins::conversation::utility::UtilityRuntime::new(
                Arc::new(GateUtility {
                    entered: enter_old_tx,
                    release: Mutex::new(Some(rel_old_rx)),
                    chunks: vec!["[[PASS]]\n旧回答".into()],
                }),
                None,
            )),
            config: crate::ModelConfig::default(),
            credentials: crate::ProviderCredentials::default(),
            queue: queue.clone(),
            subscribers: Arc::clone(&subscribers),
            state: Arc::clone(&coord.state),
            interrupt_driver: None,
            cancel: old_cancel,
            finished: false,
        };
        let old_handle = std::thread::spawn(move || run_reception_job(old_job));
        enter_old_rx
            .recv_timeout(crate::test_support::HANG)
            .unwrap();

        // 注册并立刻同步跑完新实例，使其早于旧线程退出。
        let (new_tok, new_cancel) = coord.register("overlap-id");
        assert_eq!(
            queue.bind_reception_hold("overlap-id", 1, new_tok, Instant::now() + TRIAGE_HOLD_LIMIT),
            Some(true)
        );
        let new_job = ReceptionJob {
            session_id: SessionId::new("sess-mem"),
            input_id: "overlap-id".into(),
            version: 1,
            token: new_tok,
            input_text: "查状态".into(),
            holding: true,
            locale: crate::i18n::Locale::Simplified,
            prompt: "new".into(),
            utility: Arc::new(crate::plugins::conversation::utility::UtilityRuntime::new(
                Arc::new(StubStreamUtility {
                    chunks: vec!["[[PASS]]\n新回答".into()],
                    fail: false,
                }),
                None,
            )),
            config: crate::ModelConfig::default(),
            credentials: crate::ProviderCredentials::default(),
            queue: queue.clone(),
            subscribers: Arc::clone(&subscribers),
            state: Arc::clone(&coord.state),
            interrupt_driver: None,
            cancel: new_cancel,
            finished: false,
        };
        run_reception_job(new_job);

        // 新线程已退但旧线程仍在跑：slot 必须保留，且仍识别 old_tok 为过期。
        {
            let guard = coord.state.lock().unwrap();
            assert_eq!(guard.tracked_input_count(), 1);
            assert!(guard.is_superseded("overlap-id", old_tok));
        }

        // 放行旧线程退出：不得再发任何 Cancelled/Completed 覆盖新回答，且退出后彻底清空内存。
        rel_old_tx.send(()).unwrap();
        old_handle.join().unwrap();
        assert_eq!(coord.state.lock().unwrap().tracked_input_count(), 0);
        let events = collect_reception_events(&ev_rx);
        assert!(
            !events
                .iter()
                .any(|e| e.phase == SteerReceptionPhase::Cancelled),
            "late exiting old thread must stay suppressed after newer thread finished: {events:?}"
        );
        assert_eq!(events.last().unwrap().text, "新回答");
    }
}
