mod actions;
mod execution;
pub(crate) mod guidance;
pub(crate) mod model_requests;
pub(super) mod state;
use super::*;
pub use actions::{WorkflowIntent, WorkflowRequest};
use serde_json::json;
impl TrustedProjectApplication {
    pub fn workflow_review(&self) -> Option<crate::plan_mode::documents::PlanDocument> {
        self.plan_mode
            .as_ref()
            .and_then(|plan| plan.review_document())
    }

    pub fn workflow_details(&self) -> Result<Value, ApplicationError> {
        let plan = self.plan_state();
        let goal = self.goal_overview()?;
        let task = self.task_state()?;
        let documents = crate::plan_mode::documents::historical(&self.sessions)
            .map_err(ApplicationError::new)?;
        let continuation = goal.goal.as_ref().filter(|goal_state| {
            self.goal.is_some()
                && self.plan_mode.is_some()
                && !goal.armed
                && goal_state.phase != crate::goal::GoalPhase::Complete
        });
        let links =
            continuation.map(|target| execution::PlanGoalLinks::new(&documents, &target.id));
        let documents = documents
            .iter()
            .map(|doc| {
                let projection = if self.plan_mode.is_some() {
                    self.sessions.materialize_plan(doc)
                } else {
                    Err(missing_builtin("builtin.plan_mode").to_string())
                };
                let mut value = serde_json::to_value(doc).expect("plan serializes");
                if let Some(target) = continuation.filter(|_| links.as_ref().is_some_and(|links| links.allows(&doc.id))) {
                    value["continue_goal"] = json!({"id": target.id, "revision": target.revision, "objective": target.objective});
                }
                value["projection_ready"] = json!(projection.is_ok());
                value["projection_error"] = json!(projection.err());
                value
            })
            .collect::<Vec<_>>();
        let document_state = self
            .sessions
            .plan_documents()
            .map_err(ApplicationError::new)?;
        let review = self
            .plan_mode
            .as_ref()
            .and_then(|plan| plan.review_document());
        let handoff = self.workflow.handoff.lock().expect("handoff");
        let phase = if matches!(*handoff, Some(Handoff::Plan { .. })) {
            "pending"
        } else if plan.active {
            "enabled"
        } else {
            "disabled"
        };
        let handoff_pending = handoff.is_some();
        drop(handoff);
        let todos = self.todo.as_ref().map(|s| s.snapshot()).unwrap_or_default();
        let busy = self.active_run.as_ref().is_some_and(|r| !r.is_finished())
            || self
                .active_compaction
                .as_ref()
                .is_some_and(|r| !r.is_finished());
        Ok(
            json!({"builtin_availability":self.builtin_availability(),"session":self.current_session_id(),"plan_mode":plan.active,"plan":{"phase":phase},"documents":documents,"version":document_state.version,"generation":self.workflow.generation(),"review":review,
            "handoff":handoff_pending,
            "approved_plan":plan.approved.map(|p|json!({"text":p.text,"digest":p.digest,"event_seq":p.event_seq})),
            "goal":goal,"task":task,"todos":todos.iter().take(100).map(|t|json!({"content":t.content,"status":t.status.as_str()})).collect::<Vec<_>>(),
            "todos_truncated":todos.len()>100,"busy":busy,
            "presentation":crate::i18n::UiMessage::new("web.workflow_facts_note"),"note":"Plan Mode is policy; approved plan is durable text; todo is model-maintained; Goal is durable execution state. These are distinct."}),
        )
    }
}

#[cfg(test)]
mod tests;

pub(crate) fn workflow_error(reason: impl Into<String>) -> ApplicationError {
    let reason = reason.into();
    let key = if reason.contains("session selection") || reason.contains("another session") {
        "workflow.selection_changed"
    } else if reason.contains("another unfinished goal") {
        "workflow.unfinished_goal"
    } else if reason == "Invalid or unavailable Goal handoff settings" {
        "workflow.handoff_invalid"
    } else if reason == "No handoff models remain after excluding the current model" {
        "workflow.handoff_current_only"
    } else if reason.contains("already complete") || reason.contains("goal was ended") {
        "workflow.goal_ended"
    } else if reason.contains("projection") || reason.contains("regular file") {
        "workflow.projection_unavailable"
    } else if reason.contains("changed") || reason.contains("revision") {
        "workflow.changed"
    } else if reason.contains("already pending") {
        "workflow.handoff"
    } else if reason.contains("active") || reason.contains("busy") {
        "workflow.busy"
    } else if reason.contains("no current goal") {
        "workflow.no_goal"
    } else if reason.contains("operation id conflict") {
        "workflow.operation_conflict"
    } else {
        "workflow.failed"
    };
    let presentation = if key == "workflow.failed" {
        crate::i18n::UiMessage::new(key).arg("reason", reason.clone())
    } else {
        crate::i18n::UiMessage::new(key)
    };
    let mut error = ApplicationError::new(reason);
    error.presentation = Some(Box::new(presentation));
    error
}
