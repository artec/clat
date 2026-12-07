use super::*;
use serde::Deserialize;
use serde_json::Value;

#[derive(Deserialize)]
pub(super) struct Plan {
    active: bool,
    pending: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum GoalPhase {
    Active,
    Paused,
    Blocked,
    Complete,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct GoalProjection {
    goal: Goal,
    rounds_started: Option<u64>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Goal {
    objective: String,
    phase: GoalPhase,
    blocked_reason: Option<BlockReason>,
    max_goal_rounds: Option<u64>,
}

#[derive(Deserialize)]
struct BlockReason {
    message: String,
}

#[derive(Deserialize)]
pub(super) struct Todo {
    content: String,
    status: TodoStatus,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum TodoStatus {
    Pending,
    InProgress,
    Completed,
}

pub(super) enum Row {
    Plan(Plan),
    Goal(GoalProjection),
    Todo(Todo),
}

impl Row {
    fn title(&self, locale: LocaleContext) -> &str {
        match self {
            Self::Plan(_) => locale.text("tui.dsh_plan_mode"),
            Self::Goal(goal) => &goal.goal.objective,
            Self::Todo(todo) => &todo.content,
        }
    }

    fn status(&self, locale: LocaleContext) -> &str {
        locale.text(match self {
            Self::Plan(plan) if plan.pending => "tui.dsh_plan_pending",
            Self::Plan(plan) if plan.active => "tui.dsh_plan_enabled",
            Self::Plan(_) => "tui.dsh_plan_disabled",
            Self::Goal(goal) => match goal.goal.phase {
                GoalPhase::Active => "tui.dsh_goal_active",
                GoalPhase::Paused => "tui.dsh_goal_paused",
                GoalPhase::Blocked => "tui.dsh_goal_blocked",
                GoalPhase::Complete => "tui.dsh_goal_complete",
            },
            Self::Todo(todo) => match todo.status {
                TodoStatus::Pending => "workflow.todo_pending",
                TodoStatus::InProgress => "workflow.todo_in_progress",
                TodoStatus::Completed => "workflow.todo_completed",
            },
        })
    }

    fn detail(&self, locale: LocaleContext) -> String {
        let mut lines = vec![
            self.title(locale).to_owned(),
            self.status(locale).to_owned(),
        ];
        if let Self::Goal(goal) = self {
            if let Some((rounds, limit)) = goal.rounds_started.zip(goal.goal.max_goal_rounds) {
                lines.push(
                    locale.render(
                        &UiMessage::new("tui.dsh_goal_rounds")
                            .arg("rounds", rounds)
                            .arg("limit", limit),
                    ),
                );
            }
            if let Some(reason) = &goal.goal.blocked_reason {
                lines.push(reason.message.clone());
            }
        }
        lines.join("\n\n")
    }
}

fn rows(plan: Option<&Value>, goal: Option<&Value>, todos: Option<&Value>) -> Vec<Row> {
    let plan = plan
        .and_then(|value| serde_json::from_value(value.clone()).ok())
        .map(Row::Plan);
    let goal = goal
        .and_then(|value| serde_json::from_value(value.clone()).ok())
        .map(Row::Goal);
    let todos = todos
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|value| serde_json::from_value(value.clone()).ok())
        .map(Row::Todo);
    plan.into_iter().chain(goal).chain(todos).collect()
}

impl Workbench {
    pub(super) fn workflow_count(&self) -> usize {
        self.workflow_entries.len() + self.dsh_workflow.len()
    }

    pub(super) fn workflow_text(&self, locale: LocaleContext) -> Option<(String, String)> {
        if let Some(row) = self.dsh_workflow.get(self.selection) {
            return Some((row.title(locale).to_owned(), row.detail(locale)));
        }
        self.workflow_entries
            .get(self.selection)
            .map(|row| (row.title.clone(), row.text.clone()))
    }
}

impl App {
    pub(in crate::tui) fn refresh_dsh_workbench_workflow(&mut self) {
        if self
            .workbench
            .as_ref()
            .is_none_or(|view| view.view.tab() != 3)
        {
            return;
        }
        let entries = rows(
            self.dsh_projection("plan"),
            self.dsh_projection("goal"),
            self.dsh_projection("todos"),
        );
        let view = self.workbench.as_mut().expect("workflow workbench");
        view.selection = view.selection.min(entries.len().saturating_sub(1));
        if entries.is_empty() {
            view.view = View::Workflow;
        }
        view.dsh_workflow = entries;
    }

    pub(super) fn dsh_workflow_lines(
        &self,
        view: &Workbench,
        width: usize,
        visible: usize,
    ) -> Vec<Line<'static>> {
        if view.dsh_workflow.is_empty() {
            return vec![Line::from(self.locale.text("tui.workbench_empty"))];
        }
        if view.view == View::WorkflowDetail {
            let text = view.dsh_workflow[view.selection].detail(self.locale);
            let lines = wrap_text(&text, width);
            let first = workbench_page_start(&view.offset, lines.len(), visible.max(1));
            return lines
                .into_iter()
                .skip(first)
                .take(visible)
                .map(Line::from)
                .collect();
        }
        let first = view.selection.saturating_add(1).saturating_sub(visible);
        view.dsh_workflow
            .iter()
            .enumerate()
            .skip(first)
            .take(visible)
            .map(|(index, row)| {
                let status = format!(" · {}", row.status(self.locale));
                let title = truncate_display_width(
                    row.title(self.locale),
                    width.saturating_sub(status.width() + 2),
                );
                popup::selectable_line(
                    vec![
                        Span::raw(format!(" {title}")),
                        Span::styled(status, theme::current().muted()),
                    ],
                    index == view.selection,
                )
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn dsh_workflow_retains_host_plan_transition_goal_phase_and_todo_order() {
        let result = rows(
            Some(&json!({"active": false, "pending": true})),
            Some(
                &json!({"goal": {"objective":"Reach target", "phase":"blocked",
                "blockedReason":{"message":"Awaiting review"}, "maxGoalRounds": 7}, "roundsStarted":3}),
            ),
            Some(
                &json!([{"content":"first","status":"completed"}, {"content":"second","status":"in_progress"}]),
            ),
        );
        assert!(matches!(
            &result[..],
            [
                Row::Plan(Plan {
                    active: false,
                    pending: true
                }),
                Row::Goal(GoalProjection {
                    goal: Goal {
                        phase: GoalPhase::Blocked,
                        ..
                    },
                    rounds_started: Some(3)
                }),
                Row::Todo(Todo {
                    status: TodoStatus::Completed,
                    ..
                }),
                Row::Todo(Todo {
                    status: TodoStatus::InProgress,
                    ..
                })
            ]
        ));
    }
}
