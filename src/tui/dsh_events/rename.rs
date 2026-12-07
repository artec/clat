use super::*;
use crate::dsh::{backend::RenameRequest, client::DshApiError};

impl App {
    pub(super) fn rename_dsh_session(&mut self, args: &str) {
        if !args.is_empty() {
            self.commit_dsh_rename(args.to_owned(), false);
            return;
        }
        if self
            .dsh
            .as_ref()
            .is_some_and(|dsh| dsh.rename_pending.is_none())
        {
            let prefill = self.session_title.as_deref().unwrap_or_default();
            self.rename_dialog = Some(RenameDialog::new(prefill));
        }
    }

    pub(in crate::tui) fn commit_dsh_rename(&mut self, title: String, dialog: bool) {
        let Some(dsh) = self.dsh.as_mut().filter(|dsh| dsh.connected) else {
            self.flash_message(UiMessage::new("tui.dsh_connecting"));
            return;
        };
        if dsh.rename_pending.is_some() {
            return;
        }
        let Some(session) = dsh.current_session().map(str::to_owned) else {
            self.flash_message(UiMessage::new("tui.no_active"));
            return;
        };
        let request = RenameRequest {
            id: uuid::Uuid::new_v4(),
            session,
            generation: dsh.generation,
            dialog_generation: self
                .rename_dialog
                .as_ref()
                .filter(|_| dialog)
                .map(|editor| editor.buffer.generation()),
        };
        if dsh
            .tasks
            .send(DshTask::Rename {
                request: request.clone(),
                title,
            })
            .is_ok()
        {
            dsh.rename_pending = Some(request);
            self.flash_message(UiMessage::new("tui.renaming_progress"));
        } else {
            self.flash_message(UiMessage::new("tui.dsh_connecting"));
        }
    }

    pub(super) fn dsh_renamed(&mut self, request: RenameRequest, result: Result<(), DshApiError>) {
        let Some(dsh) = self.dsh.as_mut().filter(|dsh| {
            dsh.connected
                && dsh.generation == request.generation
                && dsh.current_session() == Some(&request.session)
                && dsh.rename_pending.as_ref() == Some(&request)
        }) else {
            return;
        };
        dsh.rename_pending = None;
        match result {
            Ok(()) => {
                if let Some(generation) = request.dialog_generation
                    && self
                        .rename_dialog
                        .as_ref()
                        .is_some_and(|editor| editor.buffer.generation() == generation)
                {
                    self.rename_dialog = None;
                }
                self.flash_message(UiMessage::new("tui.rename_done"));
            }
            Err(error) => self.flash_message(
                UiMessage::new("tui.message_rename_failed_value").arg("error", error.to_string()),
            ),
        }
    }
}
