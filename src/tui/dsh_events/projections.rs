use super::*;
use crate::dsh::projections::{Baseline, Change};

impl App {
    pub(super) fn dsh_projection_baseline(&mut self, session: &str, baseline: Baseline) {
        if let Some(dsh) = self
            .dsh
            .as_mut()
            .filter(|dsh| dsh.current_session() == Some(session))
        {
            let cwd = dsh.cwd();
            dsh.projections.apply_baseline(baseline);
            if dsh.cwd() != cwd {
                self.p1.file_picker.close();
            }
            self.dsh_publish_projections();
        }
    }

    pub(super) fn dsh_projection_changes(&mut self, session: &str, seq: i64, changes: Vec<Change>) {
        if let Some(dsh) = self
            .dsh
            .as_mut()
            .filter(|dsh| dsh.current_session() == Some(session))
        {
            let cwd = dsh.cwd();
            dsh.projections.apply_changes(seq, changes);
            if dsh.cwd() != cwd {
                self.p1.file_picker.close();
            }
            self.dsh_publish_projections();
        }
    }

    pub(super) fn dsh_publish_projections(&mut self) {
        let Some(dsh) = self.dsh.as_mut() else { return };
        if let Some(title) = dsh.projections.get("title") {
            self.session_title = title.as_str().map(str::to_owned);
        }
        dsh.publish_projected_model();
        if let Some(permission) = dsh.projections.get("permissions") {
            dsh.preset = permission
                .get("currentValue")
                .and_then(Value::as_str)
                .map(str::to_owned);
            if let Some(picker) = &mut self.permission_picker {
                picker.dsh_current(dsh.preset.as_deref());
            }
        }
        self.sync_dsh_late_questions();
        self.sync_dsh_pending_steering();
        self.refresh_dsh_workbench_queue();
        self.refresh_dsh_workbench_workflow();
        self.refresh_dsh_subagent_catalog();
    }

    pub(in crate::tui) fn dsh_projection(&self, key: &str) -> Option<&Value> {
        self.dsh.as_ref()?.projections.get(key)
    }

    pub(in crate::tui) fn dsh_workflow_available(&self) -> bool {
        ["plan", "goal", "todos"]
            .iter()
            .any(|key| self.dsh_projection(key).is_some())
    }
}
