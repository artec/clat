use super::*;

impl DshState {
    fn select_session(&mut self, session: String) {
        if self.is_typert() && self.current_session() != Some(session.as_str()) {
            self.set_model_ids("?", "?");
        }
        self.current_session = Some(session);
        self.pending_round_start = None;
        self.fork_pending = false;
        self.queue_pending = None;
        self.stop_request = None;
        self.admitted_inputs.clear();
        self.projections = Default::default();
    }

    pub(super) fn resync_history(&mut self, session: &str) {
        if !self.history_loading {
            self.history_loading = true;
            self.resyncing_history = true;
            self.send_task(match self.transcript.last_applied() {
                Some(after) => DshTask::CatchUpHistory {
                    session: session.to_owned(),
                    generation: self.generation,
                    after,
                },
                None => DshTask::History {
                    session: session.to_owned(),
                },
            });
        }
    }
}

impl App {
    pub(super) fn dsh_fork_session(&mut self) {
        let Some(dsh) = self.dsh.as_mut().filter(|dsh| dsh.connected) else {
            self.flash_message(UiMessage::new("tui.dsh_connecting"));
            return;
        };
        if dsh.fork_pending {
            return;
        }
        let Some(session) = dsh.current_session() else {
            self.flash_message(UiMessage::new("tui.dsh_no_session"));
            return;
        };
        let task = DshTask::Fork {
            session: session.to_owned(),
            generation: dsh.generation,
        };
        if dsh.tasks.send(task).is_ok() {
            dsh.fork_pending = true;
            self.flash_message(UiMessage::new("tui.dsh_creating"));
        } else {
            self.flash_message(UiMessage::new("tui.dsh_connecting"));
        }
    }

    pub(super) fn dsh_fork_finished(
        &mut self,
        source: &str,
        generation: u64,
        result: Result<String, crate::dsh::client::DshApiError>,
    ) {
        let Some(dsh) = self.dsh.as_mut().filter(|dsh| {
            dsh.connected
                && dsh.fork_pending
                && dsh.current_session() == Some(source)
                && dsh.generation == generation
        }) else {
            return;
        };
        dsh.fork_pending = false;
        match result {
            Ok(session) => {
                self.dsh_switch_session(session);
                self.flash_message(UiMessage::new("tui.dsh_created"));
            }
            Err(error) => self.flash_status(error.to_string()),
        }
    }

    pub(super) fn dsh_follow_snapshot(&mut self, session: &str, cursor: i64) {
        let Some(dsh) = self
            .dsh
            .as_mut()
            .filter(|dsh| dsh.current_session() == Some(session))
        else {
            return;
        };
        if !dsh.is_typert() {
            dsh.transcript.baseline(cursor);
            return;
        }
        if let Ok(seq) = u64::try_from(cursor)
            && dsh.transcript.last_applied().is_none_or(|last| seq > last)
        {
            dsh.resync_history(session);
        }
    }

    pub(super) fn dsh_catch_up_history(
        &mut self,
        session: String,
        generation: u64,
        result: Result<HistoryPage, String>,
    ) {
        if !self.dsh.as_ref().is_some_and(|dsh| {
            dsh.connected
                && dsh.generation == generation
                && dsh.current_session() == Some(&session)
                && dsh.resyncing_history
        }) {
            return;
        }
        match result {
            Ok(page) => self.dsh_load_history(session, page.events, page.first_seq, page.has_more),
            Err(error) => self.handle_dsh_link_down(generation, error),
        }
    }

    pub(super) fn dsh_load_history(
        &mut self,
        session: String,
        events: Vec<SessionEvent>,
        first_seq: Option<u64>,
        has_more: bool,
    ) {
        let Some(dsh) = self.dsh.as_mut() else {
            return;
        };
        if dsh.current_session.as_deref() != Some(session.as_str()) {
            return;
        }
        let was_open = dsh.ws_open;
        let initial_load = dsh.history_loading;
        dsh.history_loading = false;
        let staged = std::mem::take(&mut dsh.staged_events);
        let resyncing = std::mem::take(&mut dsh.resyncing_history);
        let last_applied = dsh.transcript.last_applied();
        let overlaps = last_applied
            .zip(first_seq)
            .is_some_and(|(last, first)| first <= last.saturating_add(1));
        let replace = (initial_load && !resyncing)
            || (!overlaps && self.conversation.is_empty())
            || (resyncing && !overlaps && !events.is_empty());
        let incoming = if replace {
            dsh.transcript.load_history(&mut self.conversation, &events);
            &events[..]
        } else {
            let offset =
                last_applied.map_or(0, |last| events.partition_point(|event| event.seq <= last));
            let unseen = &events[offset..];
            for event in unseen {
                dsh.transcript.apply(&mut self.conversation, event);
            }
            unseen
        };
        if replace {
            dsh.history_before_seq = first_seq;
            dsh.older_history_request = None;
            self.conversation_has_more = has_more;
            self.conversation_history_loading = false;
            self.conversation_history_windowed = has_more;
        }
        self.dsh_fold_session_projections(incoming);
        self.dsh_publish_projections();
        for event in staged {
            self.dsh_stage_or_reduce(&session, event);
        }
        if !was_open {
            self.dsh_open_downlinks();
            self.flash_status("ready");
        }
        self.refresh_dsh_changes();
    }

    pub(super) fn dsh_prepend_history(
        &mut self,
        request: OlderHistoryRequest,
        result: Result<HistoryPage, String>,
    ) {
        let Some(dsh) = self.dsh.as_mut().filter(|dsh| {
            dsh.connected
                && dsh.generation == request.generation
                && dsh.current_session() == Some(request.session.as_str())
                && dsh.history_before_seq == Some(request.before_seq)
                && dsh.older_history_request.as_ref() == Some(&request)
        }) else {
            return;
        };
        dsh.older_history_request = None;
        self.conversation_history_loading = false;
        match result {
            Ok(page) => {
                let replay = dsh.transcript.older_history_replay(&page.events);
                dsh.history_before_seq = page.first_seq.or(dsh.history_before_seq);
                self.prepend_conversation_page(&replay, page.has_more);
            }
            Err(error) => self.flash_message(
                UiMessage::new("tui.message_history_load_failed_value").arg("error", error),
            ),
        }
    }

    pub(in crate::tui) fn dsh_load_older_history(&mut self) {
        let Some(dsh) = self.dsh.as_mut().filter(|dsh| dsh.connected) else {
            return;
        };
        let (Some(session), Some(before_seq)) =
            (dsh.current_session.clone(), dsh.history_before_seq)
        else {
            self.conversation_has_more = false;
            return;
        };
        let request = OlderHistoryRequest {
            id: uuid::Uuid::new_v4(),
            session,
            generation: dsh.generation,
            before_seq,
        };
        self.conversation_history_loading = true;
        dsh.older_history_request = Some(request.clone());
        dsh.send_task(DshTask::OlderHistory(request));
    }

    /// 装载失败的中止（审计 P2-1）：解除暂存态，已暂存的 live 帧走
    /// 完整归约补放——历史页缺席但近期活动可见，loading 不悬挂。
    pub(super) fn dsh_abort_history_loading(&mut self) {
        let Some(dsh) = self.dsh.as_mut() else {
            return;
        };
        if dsh.older_history_request.is_none() {
            self.conversation_history_loading = false;
        }
        if !dsh.history_loading {
            return;
        }
        dsh.history_loading = false;
        dsh.resyncing_history = false;
        let staged = std::mem::take(&mut dsh.staged_events);
        if let Some(session) = dsh.current_session.clone() {
            for event in staged {
                self.dsh_reduce_staged_event(&session, event);
            }
        }
    }

    /// 会话级投影 fold（latest-wins）：title / preset / contextWindow /
    /// usage——装载与间隙补齐共用（§2.6 步骤 4 的装载侧）。
    pub(super) fn dsh_fold_session_projections(&mut self, events: &[SessionEvent]) {
        let Some(dsh) = self.dsh.as_mut() else {
            return;
        };
        for event in events {
            match event.event_type.as_str() {
                "session/title" => {
                    if let Some(title) = event.data.get("title").and_then(Value::as_str) {
                        self.session_title = Some(title.to_owned());
                    }
                }
                "sandbox/mode" => {
                    if let Some(mode) = event.data.get("mode").and_then(Value::as_str) {
                        dsh.preset = Some(mode.to_owned());
                    }
                }
                "request/context" => {
                    dsh.apply_request_context(event);
                }
                "request/header" => {
                    dsh.apply_request_header(event);
                }
                "assistant/message" => {
                    if let Some(usage) = event.data.get("usage") {
                        dsh.usage.observe(usage);
                    }
                }
                "turn/start" if dsh.is_typert() => self.running = true,
                "turn/end" if dsh.is_typert() => self.running = false,
                "workspace/changes" => dsh.change_seq = Some(event.seq),
                _ => {}
            }
        }
    }

    /// 会话切换。/resume 直接进入；/new 等 Created 回执进入。
    pub(super) fn dsh_switch_session(&mut self, session: String) {
        // 拍板 A：切换即记住（下次启动优先回它；写失败 fail-soft，
        // 下次回落列表头）。restore/收养//new 全部经此，单点写入。
        let memory_path = self.dsh_memory_path.clone();
        crate::dsh::last_session::remember_last_session_at(&memory_path, &session);
        // 先落目标会话：Typert mux 的 follow 目标从 current_session 取。
        self.dsh_reset_session_interactions();
        if let Some(dsh) = self.dsh.as_mut() {
            dsh.select_session(session.clone());
        }
        // 历史读取依赖 follow 游标。worker 按顺序接收 AdoptMux 和 History。
        if self
            .dsh
            .as_ref()
            .is_some_and(|dsh| dsh.era == crate::dsh::client::DshEra::Typert)
        {
            self.dsh_open_downlinks();
        }
        let Some(dsh) = self.dsh.as_mut() else {
            return;
        };
        dsh.session_tail = session
            .chars()
            .rev()
            .take(12)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect();
        dsh.transcript = DshTranscript::new();
        dsh.projections = Default::default();
        dsh.change_seq = None;
        dsh.history_before_seq = None;
        dsh.older_history_request = None;
        dsh.unknown_events = 0;
        dsh.preset = None;
        dsh.context_window = None;
        // 档位随目标会话重投影（历史 request/header fold 恢复）。
        dsh.current_effort = None;
        dsh.usage = DshUsageAcc::new();
        self.cancel_requested = false;
        self.session_title = None;
        self.running = false;
        self.phases.finish();
        // 视图立即接管为空白（审计 P1-1）：旧会话内容绝不显示在新会话
        // 标题下——此前残留内容会把整页装载误判成间隙补齐而全数跳过
        // （fresh transcript 的 gap_before 恒 None），形成跨会话串线。
        self.conversation = self.discovery.reset_conversation(&[]);
        self.p1.file_picker.close();
        self.p1.command_palette = None;
        self.conversation_scroll_from_bottom = 0;
        self.pinned_question = None;
        self.conversation_has_more = false;
        self.conversation_history_loading = true;
        self.conversation_history_windowed = false;
        // 装载阶段显式化：整页回执前 live 帧入暂存区，回执后统一补放。
        dsh.history_loading = true;
        dsh.resyncing_history = false;
        dsh.staged_events.clear();
        let session_for_names = session.clone();
        dsh.send_task(DshTask::History { session });
        // 名字目录 prime（每连接一次）：标签从裸 id 升级为展示名
        //（2026-08-23 负责人 dogfood：`deepseek-official ·
        // deepseek-v4-flash` 应显示 `DeepSeek · <模型 Name>`，与 web 端
        // 同源）。目录是宿主全局的，切换会话不重复拉。
        if !dsh.names_primed {
            dsh.names_primed = true;
            dsh.send_task(DshTask::ModelNames {
                session: session_for_names,
            });
        }
        self.reset_dsh_changes();
        self.flash_message(UiMessage::new("tui.dsh_history"));
    }

    fn dsh_reset_session_interactions(&mut self) {
        if let Some(dsh) = self.dsh.as_mut() {
            dsh.pending_approval = None;
            dsh.pending_question = None;
            dsh.rename_pending = None;
            dsh.late_answers.clear();
        }
        self.rename_dialog = None;
        self.picker = None;
        self.pending_permission = None;
        self.permission_picker = None;
        self.pending_ask_user = None;
    }

    // ---- WS 帧归约 ----
}
