//! Read-only plan, goal and to-do views use the shared workflow projection.
use super::*;
use serde_json::Value;

pub(super) struct WorkflowEntry {
    pub(super) title: String,
    pub(super) text: String,
}

impl App {
    pub(super) fn open_workbench_workflow(&mut self) {
        if self.dsh.is_some() {
            self.workbench.as_mut().expect("open workbench").view = View::Workflow;
            self.refresh_dsh_workbench_workflow();
            return;
        }
        let request = uuid::Uuid::new_v4().to_string();
        let native = self.native_plugin_context();
        let view = self.workbench.as_mut().expect("open workbench");
        view.view = View::Workflow;
        view.selection = 0;
        view.workflow_request.clone_from(&request);
        view.workflow_session = self.session_id.clone();
        view.workflow_entries.clear();
        view.workflow_failed = false;
        view.workflow_loading = true;
        if self.session_id.is_none() {
            view.workflow_loading = false;
            return;
        }
        if let Some((client, epoch, selection)) = native {
            if let Some(ui) = self.event_sender.clone() {
                thread::spawn(move || {
                    let result = client.call("workflow.details", &serde_json::json!({}));
                    let _ = ui.send(UiEvent::Native(native::NativeEvent::WorkflowDetails(
                        epoch, selection, request, result,
                    )));
                });
            } else {
                view.workflow_loading = false;
                view.workflow_failed = true;
            }
        } else if self.native.is_some() {
            view.workflow_loading = false;
            view.workflow_failed = true;
        } else {
            let result = self
                .application
                .as_ref()
                .and_then(|app| app.workflow_details().ok());
            view.workflow_loading = false;
            match result {
                Some(value) => view.workflow_entries = workflow_entries(&value, self.locale),
                None => view.workflow_failed = true,
            }
        }
    }

    pub(in crate::tui) fn refresh_dsh_workbench_workflow(&mut self) {
        if self
            .workbench
            .as_ref()
            .is_none_or(|view| view.view.tab() != 3)
        {
            return;
        }
        let entries = self.dsh_workflow_entries();
        let view = self.workbench.as_mut().expect("workflow workbench");
        view.workflow_entries = entries;
        view.workflow_loading = false;
        view.selection = view
            .selection
            .min(view.workflow_entries.len().saturating_sub(1));
        if view.workflow_entries.is_empty() {
            view.view = View::Workflow;
        }
    }

    fn dsh_workflow_entries(&self) -> Vec<WorkflowEntry> {
        let mut entries = Vec::new();
        if let Some(plan) = self.dsh_projection("plan")
            && let Some(active) = plan["active"].as_bool()
        {
            let state = self.locale.text(if plan["pending"] == true {
                "tui.dsh_plan_pending"
            } else if active {
                "workflow.planning"
            } else {
                "workflow.normal"
            });
            entries.push(WorkflowEntry {
                title: self.locale.text("workflow.work_mode").into(),
                text: state.into(),
            });
        }
        if let Some(projection) = self.dsh_projection("goal")
            && let Some(objective) = projection["goal"]["objective"].as_str()
        {
            let goal = &projection["goal"];
            let key = match goal["phase"].as_str() {
                Some("active") => "tui.dsh_goal_active",
                Some("paused") => "workflow.paused",
                Some("blocked") => "workflow.blocked",
                Some("complete") => "workflow.complete",
                _ => "tui.workbench_unavailable",
            };
            let mut detail = format!("{}\n\n{}", self.locale.text(key), objective);
            if let Some(reason) = goal["blockedReason"]["message"].as_str() {
                detail.push_str("\n\n");
                detail.push_str(reason);
            }
            entries.push(WorkflowEntry {
                title: self.locale.text("workflow.current_goal").into(),
                text: detail,
            });
        }
        if let Some(todos) = self.dsh_projection("todos").and_then(Value::as_array) {
            entries.extend(todos.iter().filter_map(|item| {
                let content = item["content"].as_str()?;
                let key = match item["status"].as_str()? {
                    "pending" => "workflow.todo_pending",
                    "in_progress" => "workflow.todo_in_progress",
                    "completed" => "workflow.todo_completed",
                    _ => return None,
                };
                let status = self.locale.text(key);
                Some(WorkflowEntry {
                    title: format!("{content} · {status}"),
                    text: format!("{status}\n\n{content}"),
                })
            }));
        }
        entries
    }

    pub(in crate::tui) fn workbench_workflow_reply(
        &mut self,
        epoch: u64,
        selection: u64,
        request: &str,
        result: Result<Value, String>,
    ) {
        if self.native_selection_identity() != Some((epoch, selection)) {
            return;
        }
        let Some(view) = self.workbench.as_mut() else {
            return;
        };
        if !matches!(view.view, View::Workflow)
            || view.workflow_request != request
            || view.workflow_session != self.session_id
        {
            return;
        }
        view.workflow_loading = false;
        match result {
            Ok(value)
                if value["session"].as_str() == self.session_id.as_ref().map(|id| id.as_str()) =>
            {
                view.workflow_entries = workflow_entries(&value, self.locale);
            }
            _ => view.workflow_failed = true,
        }
    }

    pub(super) fn workflow_lines(
        &self,
        view: &Workbench,
        width: usize,
        visible: usize,
    ) -> Vec<Line<'static>> {
        if view.workflow_loading {
            return vec![Line::from(self.locale.text("tui.workbench_loading"))];
        }
        if view.workflow_failed {
            return vec![Line::from(self.locale.text("tui.workbench_unavailable"))];
        }
        if view.workflow_entries.is_empty() {
            return vec![Line::from(self.locale.text("tui.workbench_empty"))];
        }
        if matches!(view.view, View::WorkflowDetail) {
            let entry = &view.workflow_entries[view.selection];
            let lines = wrap_text(&entry.text, width);
            let first = workbench_page_start(&view.offset, lines.len(), visible.max(1));
            return lines
                .into_iter()
                .skip(first)
                .take(visible)
                .map(Line::from)
                .collect();
        }
        let first = view.selection.saturating_add(1).saturating_sub(visible);
        view.workflow_entries
            .iter()
            .enumerate()
            .skip(first)
            .take(visible)
            .map(|(i, entry)| {
                let (name, status) = entry.title.rsplit_once(" · ").unwrap_or((&entry.title, ""));
                let suffix = if status.is_empty() {
                    String::new()
                } else {
                    format!(" · {status}")
                };
                let room = width.saturating_sub(suffix.width() + 2);
                let shown = truncate_display_width(name, room);
                let mut spans = vec![Span::raw(format!(" {shown}"))];
                if !suffix.is_empty() {
                    spans.push(Span::styled(suffix, theme::current().muted()));
                }
                popup::selectable_line(spans, i == view.selection)
            })
            .collect()
    }
}

fn workflow_entries(value: &Value, locale: LocaleContext) -> Vec<WorkflowEntry> {
    let mut entries = Vec::new();
    for doc in value["documents"].as_array().into_iter().flatten().rev() {
        let (Some(title), Some(text), Some(revision)) = (
            doc["title"].as_str(),
            doc["text"].as_str(),
            doc["revision"].as_u64(),
        ) else {
            continue;
        };
        let status = locale.text(if doc["approved"] == true {
            "workflow.approved"
        } else {
            "workflow.draft"
        });
        let meta = locale.render(
            &UiMessage::new("workflow.plan_revision")
                .arg("revision", revision)
                .arg("status", status),
        );
        entries.push(WorkflowEntry {
            title: format!("{} · {title} · {meta}", locale.text("workflow.plans")),
            text: text.into(),
        });
    }
    if let Some(goal) = goal_entry(value, locale) {
        entries.push(goal);
    }
    for todo in value["todos"].as_array().into_iter().flatten() {
        let Some(text) = todo["content"].as_str() else {
            continue;
        };
        let status = match todo["status"].as_str() {
            Some("pending") => locale.text("workflow.todo_pending"),
            Some("in_progress") => locale.text("workflow.todo_in_progress"),
            Some("completed") => locale.text("workflow.todo_completed"),
            _ => "",
        };
        entries.push(WorkflowEntry {
            title: format!("{} · {text} · {status}", locale.text("workflow.todos")),
            text: if status.is_empty() {
                text.into()
            } else {
                format!("{text}\n\n{status}")
            },
        });
    }
    entries
}

fn goal_entry(value: &Value, locale: LocaleContext) -> Option<WorkflowEntry> {
    let goal = value["goal"]["goal"]["objective"].as_str()?;
    let state = &value["goal"]["goal"];
    let mut text = goal.to_owned();
    if let Some(status) = goal_status(value) {
        text.push_str(&format!("\n\n{}", locale.text(status)));
    }
    if let (Some(rounds), Some(tokens)) = (
        state["roundsStarted"].as_u64(),
        state["tokensUsed"].as_u64(),
    ) {
        let progress = UiMessage::new("workflow.goal_progress")
            .arg("rounds", rounds)
            .arg("tokens", tokens);
        text.push_str(&format!("\n{}", locale.render(&progress)));
    }
    if let Some(result) = state["lastResult"].as_str().filter(|s| !s.is_empty()) {
        let rendered = if result == crate::goal::ACCEPTED_BY_USER_RESULT {
            locale.text("workflow.accepted_by_user")
        } else {
            result
        };
        text.push_str(&format!(
            "\n\n{}\n{rendered}",
            locale.text("workflow.latest_result")
        ));
    }
    if let Some(reason) = state["blockedReason"]["message"]
        .as_str()
        .filter(|s| !s.is_empty())
    {
        text.push_str(&format!("\n\n{reason}"));
    }
    Some(WorkflowEntry {
        title: format!("{} · {goal}", locale.text("workflow.goals")),
        text,
    })
}

fn goal_status(value: &Value) -> Option<&'static str> {
    let goal = &value["goal"]["goal"];
    if goal["blockedReason"]["code"] == "awaiting-user-acceptance" {
        return Some("workflow.awaiting_acceptance");
    }
    let phase = goal["phase"].as_str()?;
    if phase != "complete"
        && matches!(phase, "active" | "blocked" | "paused")
        && value["goal"]["armed"] == true
        && value["busy"] == true
    {
        return Some("workflow.running");
    }
    match phase {
        "complete" => Some("workflow.complete"),
        "blocked" => Some("workflow.blocked"),
        "active" | "paused" => Some("workflow.paused"),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clat_core::client_ports::presentation::Locale;

    #[test]
    fn workflow_view_keeps_each_plan_revision_and_full_content() {
        let value = serde_json::json!({
            "documents": [
                {"id":"p", "revision":1, "title":"draft", "text":"first revision", "approved":false},
                {"id":"p", "revision":2, "title":"draft", "text":"second revision\nfull text", "approved":true}
            ],
            "goal":{"goal":{"objective":"finish goal"}},
            "todos":[{"content":"check evidence", "status":"pending"}]
        });
        let entries = workflow_entries(&value, LocaleContext::default());
        assert_eq!(entries.len(), 4);
        assert_eq!(entries[0].text, "second revision\nfull text");
        assert_eq!(entries[1].text, "first revision");
        assert_eq!(entries[2].text, "finish goal");
        assert!(entries[3].text.starts_with("check evidence"));
    }

    #[test]
    fn goal_view_uses_actual_status_progress_and_failure_details() {
        let value = serde_json::json!({"goal":{"armed":false,"goal":{
            "objective":"deliver", "phase":"blocked", "roundsStarted":2,
            "tokensUsed":150, "limits":{"maxRounds":8,"maxTokens":1000},
            "blockedReason":{"code":"error","message":"diagnostic"}, "lastResult":"partial"
        }}});
        let locale = LocaleContext::default();
        let entries = workflow_entries(&value, locale);
        assert_eq!(entries.len(), 1);
        assert!(entries[0].text.contains(locale.text("workflow.blocked")));
        // 上限移除后进度行不再带分母（d9c8b65b/82d7b3df）：按实际值渲染。
        let progress = locale.render(
            &UiMessage::new("workflow.goal_progress")
                .arg("rounds", 2)
                .arg("tokens", 150),
        );
        assert!(entries[0].text.contains(&progress));
        assert!(entries[0].text.contains("diagnostic"));
        assert!(entries[0].text.contains("partial"));
    }

    #[test]
    fn accepted_goal_result_is_translated_and_authored_text_stays_verbatim() {
        let accepted = serde_json::json!({"goal":{"armed":false,"goal":{
            "objective":"deliver", "phase":"complete",
            "lastResult": crate::goal::ACCEPTED_BY_USER_RESULT
        }}});
        let authored = serde_json::json!({"goal":{"armed":false,"goal":{
            "objective":"deliver", "phase":"complete", "lastResult":"partial"
        }}});
        for locale in [Locale::English, Locale::Simplified, Locale::Traditional] {
            let context = LocaleContext::new(locale);
            let text = &workflow_entries(&accepted, context)[0].text;
            assert!(text.contains(context.text("workflow.accepted_by_user")));
            if locale != Locale::English {
                assert!(!text.contains(crate::goal::ACCEPTED_BY_USER_RESULT));
            }
            let authored_text = &workflow_entries(&authored, context)[0].text;
            assert!(authored_text.contains("partial"));
            assert!(!authored_text.contains(context.text("workflow.accepted_by_user")));
        }
    }
}
