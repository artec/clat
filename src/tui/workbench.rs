//! Keyboard-driven navigation for transcript and project tools.
use super::*;
mod git;
mod operations;
pub(in crate::tui) mod rewind;
mod shortcuts;
mod tabs;
mod workflow;

#[derive(Default)]
pub(super) struct Workbench {
    view: View,
    selection: usize,
    offset: std::cell::Cell<usize>,
    rounds: Vec<conversation::RoundSummary>,
    queue: Vec<crate::application::NextTurnItem>,
    queue_remove_selected: bool,
    allowance_request: String,
    allowance_route: String,
    allowance: Option<serde_json::Value>,
    allowance_failed: bool,
    workflow_request: String,
    workflow_session: Option<SessionId>,
    workflow_loading: bool,
    workflow_failed: bool,
    workflow_entries: Vec<workflow::WorkflowEntry>,
    git: git::GitState,
    operations: operations::OperationsState,
    rewind: rewind::RewindState,
}

#[cfg(all(test, feature = "runtime-tests"))]
mod tests {
    use super::*;
    use crate::tui::snapshot_tests::Harness;

    #[test]
    fn allowance_uses_only_quota_and_drops_an_old_model_route() {
        let harness = Harness::trusted("workbench-allowance", 80, 24);
        let app = &harness.app;
        let mut view = Workbench {
            allowance_route: app.allowance_route(),
            allowance: Some(serde_json::json!({
                "updated_at": 1_700_000_000_000_u64,
                "items": [
                    {"kind":"money", "value":"12345", "unit":"USD"},
                    {"kind":"quota", "value":"87", "unit":"%", "window_hours":5,
                     "reset_at":1_700_003_600_000_u64}
                ]
            })),
            ..Workbench::default()
        };
        let lines = app
            .allowance_lines(&view)
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join("\n");
        assert!(lines.contains("87%"));
        assert!(lines.contains("UTC"));
        assert!(!lines.contains("12345"));
        view.allowance_route = "old model".into();
        let stale = app
            .allowance_lines(&view)
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join("\n");
        assert!(!stale.contains("87%"));
    }

    #[test]
    fn round_jump_resolves_identity_after_the_transcript_layout_changes() {
        let mut harness = Harness::trusted("round-jump-changing-layout", 80, 24);
        let app = &mut harness.app;
        app.conversation_area = Rect::new(0, 0, 80, 12);
        app.conversation.set_rounds_context(false);
        app.conversation.push_user("first".into());
        app.conversation.begin_live_round();
        app.conversation
            .push_assistant_for_test(&"earlier process ".repeat(100));
        app.conversation.push_assistant_for_test("first answer");
        app.conversation.finish_live_round();
        app.conversation.push_user("second".into());
        app.conversation.begin_live_round();
        app.conversation
            .push_assistant_for_test(&"second answer ".repeat(200));
        app.conversation.finish_live_round();
        let width = conversation_wrap_width(app.conversation_area);
        let rounds = app.conversation.round_summaries(width, app.card_visibility);
        let identity = rounds[1].identity;
        let old_row = app
            .conversation
            .row_for_anchor((identity, 0), app.card_visibility)
            .unwrap();
        app.workbench = Some(Workbench {
            view: View::Rounds,
            selection: 1,
            rounds,
            ..Default::default()
        });
        assert!(
            app.conversation
                .toggle_replay_round_at(0, usize::MAX, app.card_visibility)
                .is_some()
        );
        app.conversation.ensure_rendered(width);
        let new_row = app
            .conversation
            .row_for_anchor((identity, 0), app.card_visibility)
            .unwrap();
        assert!(new_row > old_row);
        let expected = app
            .conversation
            .total_lines(app.card_visibility)
            .saturating_sub(app.conversation_visible_rows())
            .saturating_sub(new_row);
        app.handle_workbench_key(KeyEvent::from(KeyCode::Enter));
        assert_eq!(app.conversation_scroll_from_bottom, expected);
    }

    #[test]
    fn queue_actions_support_arrows_and_require_a_separate_remove_confirmation() {
        let mut harness = Harness::trusted("queue-keyboard", 80, 24);
        let app = &mut harness.app;
        app.workbench = Some(Workbench {
            view: View::Queue,
            queue: vec![crate::application::NextTurnItem {
                id: "item".into(),
                text: "draft".into(),
            }],
            ..Default::default()
        });
        app.handle_workbench_key(KeyEvent::from(KeyCode::Enter));
        assert!(matches!(
            app.workbench.as_ref().unwrap().view,
            View::QueueDetail
        ));
        app.handle_workbench_key(KeyEvent::from(KeyCode::Right));
        app.handle_workbench_key(KeyEvent::from(KeyCode::Enter));
        assert!(matches!(
            app.workbench.as_ref().unwrap().view,
            View::QueueDelete
        ));
        app.handle_workbench_key(KeyEvent::from(KeyCode::Esc));
        assert!(matches!(app.workbench.as_ref().unwrap().view, View::Queue));
        assert_eq!(app.workbench.as_ref().unwrap().queue[0].text, "draft");
    }
}

#[derive(Clone, Copy, Default)]
enum View {
    #[default]
    Rounds,
    Queue,
    QueueDetail,
    QueueDelete,
    Allowance,
    Workflow,
    WorkflowDetail,
    Git,
    Operations,
    Rewind,
}

impl App {
    pub(super) fn allowance_route(&self) -> String {
        format!(
            "{}\n{}\n{}\n{}",
            self.config.endpoint,
            self.config.model,
            self.config.preset.as_deref().unwrap_or_default(),
            self.config.protocol
        )
    }

    fn open_workbench_allowance(&mut self) {
        let request = uuid::Uuid::new_v4().to_string();
        let route = self.allowance_route();
        let native_context = self.native_plugin_context();
        let view = self.workbench.as_mut().expect("open workbench");
        view.view = View::Allowance;
        view.offset.set(0);
        view.allowance_request.clone_from(&request);
        view.allowance_route.clone_from(&route);
        view.allowance = None;
        view.allowance_failed = false;
        if self.session_id.is_none() {
            view.allowance_failed = true;
            return;
        }
        if let Some((client, epoch, selection)) = native_context {
            let Some(ui) = self.event_sender.clone() else {
                view.allowance_failed = true;
                return;
            };
            thread::spawn(move || {
                let result = client.call("conversation.stats", &serde_json::json!({}));
                let _ = ui.send(UiEvent::Native(native::NativeEvent::Allowance(
                    epoch, selection, request, route, result,
                )));
            });
        } else if self.native.is_some() {
            view.allowance_failed = true;
        } else {
            match self
                .application
                .as_ref()
                .and_then(|app| app.conversation_stats().ok())
            {
                Some(stats) => view.allowance = Some(stats["allowance"].clone()),
                None => view.allowance_failed = true,
            }
        }
    }

    pub(super) fn refresh_workbench_allowance(&mut self) {
        let Some(offset) = self
            .workbench
            .as_ref()
            .filter(|view| matches!(view.view, View::Allowance))
            .map(|view| view.offset.get())
        else {
            return;
        };
        self.open_workbench_allowance();
        if let Some(view) = self.workbench.as_mut() {
            view.offset.set(offset);
        }
    }

    pub(super) fn workbench_allowance_reply(
        &mut self,
        epoch: u64,
        selection: u64,
        request: &str,
        route: &str,
        result: Result<serde_json::Value, String>,
    ) {
        if self.native_selection_identity() != Some((epoch, selection))
            || self.allowance_route() != route
        {
            return;
        }
        let Some(view) = self.workbench.as_mut() else {
            return;
        };
        if !matches!(view.view, View::Allowance) || view.allowance_request != request {
            return;
        }
        match result {
            Ok(stats) => view.allowance = Some(stats["allowance"].clone()),
            Err(_) => view.allowance_failed = true,
        }
    }

    fn allowance_lines(&self, view: &Workbench) -> Vec<Line<'static>> {
        if view.allowance_failed || view.allowance_route != self.allowance_route() {
            return vec![Line::from(self.locale.text("tui.allowance_unavailable"))];
        }
        let Some(value) = &view.allowance else {
            return vec![Line::from(self.locale.text("tui.allowance_loading"))];
        };
        if value["status"] == "loading" {
            return vec![Line::from(self.locale.text("tui.allowance_loading"))];
        }
        let mut rows = Vec::new();
        for item in value["items"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|item| item["kind"] == "quota" && item["unit"] == "%")
        {
            if let Some(amount) = item["value"].as_str() {
                rows.push(Line::from(self.locale.render(
                    &UiMessage::new("tui.allowance_remaining").arg("value", amount),
                )));
            }
            if let Some(hours) = item["window_hours"].as_u64() {
                rows.push(Line::from(self.locale.render(
                    &UiMessage::new("tui.allowance_window").arg("hours", hours),
                )));
            }
            if let Some(time) = item["reset_at"]
                .as_u64()
                .and_then(|value| i64::try_from(value).ok())
            {
                rows.push(Line::from(
                    self.locale.render(
                        &UiMessage::new("tui.allowance_reset")
                            .arg("time", session_picker::format_timestamp_utc(time)),
                    ),
                ));
            }
        }
        if rows.is_empty() {
            rows.push(Line::from(self.locale.text("tui.allowance_unavailable")));
        } else if let Some(time) = value["updated_at"]
            .as_u64()
            .and_then(|value| i64::try_from(value).ok())
        {
            rows.push(Line::from(
                self.locale.render(
                    &UiMessage::new("tui.allowance_checked")
                        .arg("time", session_picker::format_timestamp_utc(time)),
                ),
            ));
        }
        rows
    }

    fn workbench_queue(&self) -> Vec<crate::application::NextTurnItem> {
        if let Some(native) = &self.native {
            let mut items = native.next_turn.clone();
            if let Some(retry) = &native.selected_queue_retry
                && self.session_id.as_ref().map(|id| id.as_str()) == Some(retry.session.as_str())
                && !items.iter().any(|item| item.id == retry.item_id)
            {
                items.push(crate::application::NextTurnItem {
                    id: retry.item_id.clone(),
                    text: retry.text.clone(),
                });
            }
            return items;
        }
        self.application
            .as_ref()
            .map(|app| app.next_turn_queue())
            .unwrap_or_default()
    }

    pub(super) fn handle_workbench_key(&mut self, key: KeyEvent) -> bool {
        let toggle = self.bindings.matches(keymap::Action::Workbench, key);
        if self.workbench.is_none() {
            if !toggle {
                return false;
            }
            self.select_workbench_tab(0);
            return true;
        }
        if self.workbench_tab_key(key) {
            return true;
        }
        if self
            .workbench
            .as_ref()
            .is_some_and(|view| matches!(view.view, View::Git))
        {
            self.handle_workbench_git_key(key);
            return true;
        }
        if self
            .workbench
            .as_ref()
            .is_some_and(|view| matches!(view.view, View::Operations))
        {
            self.handle_workbench_operations_key(key);
            return true;
        }
        if self
            .workbench
            .as_ref()
            .is_some_and(|view| matches!(view.view, View::Rewind))
        {
            self.handle_rewind_key(key);
            return true;
        }
        let visible_rows = self.conversation_visible_rows();

        let Some(view) = self.workbench.as_mut() else {
            return false;
        };
        match (view.view, key.code) {
            (View::Rounds | View::Queue | View::Allowance | View::Workflow, _) if toggle => {
                self.workbench = None;
            }
            (View::Rounds | View::Queue | View::Allowance | View::Workflow, KeyCode::Esc) => {
                self.workbench = None
            }
            (View::WorkflowDetail, KeyCode::Esc) => {
                view.view = View::Workflow;
                view.offset.set(0);
            }
            (View::QueueDetail | View::QueueDelete, KeyCode::Esc) => {
                view.view = View::Queue;
                view.offset.set(0);
            }
            (View::Rounds | View::Queue, KeyCode::Up) => {
                view.selection = view.selection.saturating_sub(1);
            }
            (View::Rounds, KeyCode::Down) => {
                view.selection = (view.selection + 1).min(view.rounds.len().saturating_sub(1));
            }
            (View::Queue, KeyCode::Down) => {
                view.selection = (view.selection + 1).min(view.queue.len().saturating_sub(1));
            }
            (View::Rounds, KeyCode::Enter) => {
                if let Some(identity) = view.rounds.get(view.selection).map(|round| round.identity)
                {
                    let width = conversation_wrap_width(self.conversation_area);
                    self.conversation.ensure_rendered(width);
                    let total = self.conversation.total_lines(self.card_visibility);
                    if let Some(row) = self
                        .conversation
                        .row_for_anchor((identity, 0), self.card_visibility)
                    {
                        self.pinned_question = None;
                        self.conversation_scroll_from_bottom =
                            total.saturating_sub(visible_rows).saturating_sub(row);
                    }
                    self.workbench = None;
                }
            }
            (View::Queue, KeyCode::Enter) if !view.queue.is_empty() => {
                view.view = View::QueueDetail;
                view.offset.set(0);
                view.queue_remove_selected = false;
            }
            (View::QueueDetail, KeyCode::Left) => view.queue_remove_selected = false,
            (View::QueueDetail, KeyCode::Right) => view.queue_remove_selected = true,
            (View::QueueDetail, KeyCode::Enter) if view.queue_remove_selected => {
                view.view = View::QueueDelete;
            }
            (View::QueueDetail, KeyCode::Enter) | (View::QueueDelete, KeyCode::Enter) => {
                let recall = matches!(view.view, View::QueueDetail);
                if let Some(item) = view.queue.get(view.selection).cloned() {
                    self.workbench = None;
                    self.select_next_turn(&item, recall);
                }
            }
            (View::QueueDetail, KeyCode::Up) => {
                view.offset.set(view.offset.get().saturating_sub(1))
            }
            (View::QueueDetail, KeyCode::Down) => {
                view.offset.set(view.offset.get().saturating_add(1))
            }
            (View::QueueDetail, KeyCode::PageUp) => {
                view.offset.set(view.offset.get().saturating_sub(10))
            }
            (View::QueueDetail, KeyCode::PageDown) => {
                view.offset.set(view.offset.get().saturating_add(10))
            }
            (View::Allowance, KeyCode::Up) => view.offset.set(view.offset.get().saturating_sub(1)),
            (View::Allowance, KeyCode::Down) => {
                view.offset.set(view.offset.get().saturating_add(1))
            }
            (View::Workflow, KeyCode::Up) => view.selection = view.selection.saturating_sub(1),
            (View::Workflow, KeyCode::Down) => {
                view.selection =
                    (view.selection + 1).min(view.workflow_entries.len().saturating_sub(1))
            }
            (View::Workflow, KeyCode::Enter) if !view.workflow_entries.is_empty() => {
                view.view = View::WorkflowDetail;
                view.offset.set(0);
            }
            (View::WorkflowDetail, KeyCode::Up) => {
                view.offset.set(view.offset.get().saturating_sub(1))
            }
            (View::WorkflowDetail, KeyCode::Down) => {
                view.offset.set(view.offset.get().saturating_add(1))
            }
            (View::WorkflowDetail, KeyCode::PageUp) => {
                view.offset.set(view.offset.get().saturating_sub(10))
            }
            (View::WorkflowDetail, KeyCode::PageDown) => {
                view.offset.set(view.offset.get().saturating_add(10))
            }
            (View::QueueDetail, KeyCode::Char('d' | 'D')) => view.view = View::QueueDelete,
            (View::QueueDetail, KeyCode::Char('r' | 'R'))
            | (View::QueueDelete, KeyCode::Char('y' | 'Y')) => {
                let recall = matches!(view.view, View::QueueDetail);
                if let Some(item) = view.queue.get(view.selection).cloned() {
                    self.select_next_turn(&item, recall);
                    self.workbench = None;
                }
            }
            (View::QueueDelete, KeyCode::Char('n' | 'N')) => view.view = View::QueueDetail,
            _ => {}
        }
        true
    }

    pub(super) fn draw_workbench(&mut self, frame: &mut Frame, area: Rect) {
        let Some(view) = &self.workbench else { return };
        let confirming = matches!(view.view, View::QueueDelete);
        let size = if confirming {
            DialogSize::Small
        } else {
            DialogSize::Detail
        };
        let visible = usize::from(
            size.layout(area, usize::from(!confirming), usize::MAX, 1)
                .body
                .height,
        );
        let (title, mut rows) = match view.view {
            View::Rounds => {
                let first = view.selection.saturating_add(1).saturating_sub(visible);
                let rows = view
                    .rounds
                    .iter()
                    .enumerate()
                    .skip(first)
                    .take(visible)
                    .map(|(index, round)| {
                        let question = round.question.replace('\n', " ");
                        let answer = round.answer.replace('\n', " ");
                        let label = round.turn.map(|turn| turn.to_string()).unwrap_or_else(|| {
                            self.locale.text("tui.workbench_live_turn").to_owned()
                        });
                        popup::selectable_line(
                            vec![
                                Span::styled(format!(" {label} · "), theme::current().dim()),
                                Span::raw(question),
                                Span::styled(format!("  {answer}"), theme::current().muted()),
                            ],
                            index == view.selection,
                        )
                    })
                    .collect();
                (self.locale.text("tui.workbench_rounds"), rows)
            }
            View::Queue => {
                let first = view.selection.saturating_add(1).saturating_sub(visible);
                let rows = view
                    .queue
                    .iter()
                    .enumerate()
                    .skip(first)
                    .take(visible)
                    .map(|(index, item)| {
                        popup::selectable_row(
                            &format!(" {}", item.text.replace('\n', " ")),
                            "",
                            index == view.selection,
                        )
                    })
                    .collect();
                (self.locale.text("tui.workbench_queue"), rows)
            }
            View::QueueDetail | View::QueueDelete => (
                self.locale.text("tui.workbench_queue"),
                self.queue_detail_lines(view, size.inner_width(area), visible),
            ),
            View::Allowance => {
                let lines = self.allowance_lines(view);
                let first = workbench_page_start(&view.offset, lines.len(), visible);
                (
                    self.locale.text("tui.workbench_allowance"),
                    lines.into_iter().skip(first).take(visible).collect(),
                )
            }
            View::Workflow | View::WorkflowDetail => (
                self.locale.text("tui.workbench_workflow"),
                self.workflow_lines(view, area, visible),
            ),
            View::Git => (
                self.locale.text("tui.workbench_git"),
                self.git_lines(view, area, visible),
            ),
            View::Operations => (
                self.locale.text("tui.workbench_operations"),
                self.operations_lines(view, area, visible),
            ),
            View::Rewind => (
                self.locale.text("tui.rewind_title"),
                self.rewind_lines(view, area, visible),
            ),
        };
        if rows.is_empty() {
            rows.push(Line::styled(
                self.locale.text("tui.workbench_empty"),
                theme::style(theme::Role::Dim),
            ));
        }
        let layout = size.layout(area, usize::from(!confirming), rows.len(), 1);
        self.layout.modal(layout.outer);
        paint_dialog(frame, layout.outer, title, confirming);
        if !layout.head.is_empty() {
            let tabs = self.workbench_tab_bar(layout.head);
            frame.render_widget(tabs, layout.head);
        }
        popup::hover_selectable(&mut rows, layout.body, &self.layout);
        frame.render_widget(Paragraph::new(rows), layout.body);
        let key = if confirming {
            "tui.queue_confirm_remove"
        } else {
            "tui.workbench_tab_footer"
        };
        frame.render_widget(popup::shortcut_footer(self.locale.text(key)), layout.footer);
    }

    fn queue_detail_lines(
        &self,
        view: &Workbench,
        width: usize,
        visible: usize,
    ) -> Vec<Line<'static>> {
        let item = &view.queue[view.selection];
        let lines = wrap_text(&item.text, width.max(1));
        let room = if matches!(view.view, View::QueueDelete) {
            visible
        } else {
            visible.saturating_sub(2)
        };
        let first = workbench_page_start(&view.offset, lines.len(), room.max(1));
        let mut rows: Vec<_> = lines
            .into_iter()
            .skip(first)
            .take(room)
            .map(Line::from)
            .collect();
        if matches!(view.view, View::QueueDetail) {
            rows.push(Line::from(format!(
                "{} {}    {} {}",
                if view.queue_remove_selected {
                    " "
                } else {
                    "›"
                },
                self.locale.text("tui.queue_action_recall"),
                if view.queue_remove_selected {
                    "›"
                } else {
                    " "
                },
                self.locale.text("tui.queue_action_remove"),
            )));
        }
        if matches!(view.view, View::QueueDetail) {
            rows.push(Line::from(self.locale.text("tui.queue_detail_keys")));
        }
        rows
    }
}

fn workbench_page_start(offset: &std::cell::Cell<usize>, total: usize, visible: usize) -> usize {
    let start = offset.get().min(total.saturating_sub(visible.max(1)));
    offset.set(start);
    start
}
