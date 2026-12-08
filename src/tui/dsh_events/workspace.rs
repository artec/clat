use super::*;
use crate::dsh::{client::DshApiError, workspace as native_workspace};

impl App {
    pub(super) fn dsh_workspace_frame(&mut self, frame: native_workspace::Frame) {
        let Some(dsh) = self.dsh.as_mut() else { return };
        native_workspace::apply(&mut dsh.workspace_state, frame);
        if let Some(picker) = &mut self.session_picker {
            picker.dsh_workspace(dsh.workspace_state.as_ref());
        }
    }

    pub(in crate::tui) fn dsh_organize(
        &mut self,
        session: String,
        operation: native_workspace::Operation,
    ) {
        let Some(dsh) = self.dsh.as_mut() else { return };
        if !dsh.connected || dsh.organizing_session.is_some() || dsh.workspace_state.is_none() {
            self.flash_message(UiMessage::new("tui.dsh_listing"));
            return;
        }
        let task = DshTask::Organize {
            session: session.clone(),
            generation: dsh.generation,
            operation,
        };
        if dsh.tasks.send(task).is_ok() {
            dsh.organizing_session = Some((session, operation));
        }
    }

    pub(super) fn dsh_organized(&mut self, generation: u64, result: Result<(), DshApiError>) {
        let Some(dsh) = self.dsh.as_mut().filter(|dsh| dsh.generation == generation) else {
            return;
        };
        let Some((id, operation)) = dsh.organizing_session.take() else {
            return;
        };
        if let Err(error) = result {
            if operation == native_workspace::Operation::Archive
                && error.code == "workspace/session-active"
                && self
                    .session_picker
                    .as_mut()
                    .is_some_and(|picker| picker.confirm_stop_and_archive(&id))
            {
                return;
            }
            self.flash_status(error.to_string());
        }
    }
}
