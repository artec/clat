use super::*;
use crate::dsh::client::{DshApiError, DshEra};
use crate::dsh::commands::{Catalog, CommandOutcome, PermissionCatalog, Submission};

impl DshState {
    pub(in crate::tui) fn is_typert(&self) -> bool {
        self.era == DshEra::Typert
    }
}

impl App {
    pub(super) fn open_dsh_permission_picker(&mut self) {
        let Some(dsh) = self.dsh.as_mut().filter(|dsh| dsh.connected) else {
            self.flash_message(UiMessage::new("tui.dsh_connecting"));
            return;
        };
        let Some(session) = dsh.current_session().map(str::to_owned) else {
            self.flash_message(UiMessage::new("tui.dsh_no_session"));
            return;
        };
        dsh.permission_request = dsh.permission_request.wrapping_add(1);
        let request = dsh.permission_request;
        self.permission_picker =
            Some(super::super::permission_picker::PermissionPicker::dsh_loading(request));
        dsh.send_task(DshTask::PermissionCatalog {
            session,
            generation: dsh.generation,
            request,
        });
    }

    pub(super) fn dsh_permissions_loaded(
        &mut self,
        session: &str,
        generation: u64,
        request: u64,
        result: Result<PermissionCatalog, DshApiError>,
    ) {
        if !self.matches_dsh_command_context(session, generation) {
            return;
        }
        let Some(picker) = &mut self.permission_picker else {
            return;
        };
        let current = self.dsh.as_ref().and_then(|dsh| dsh.preset.as_deref());
        picker.dsh_loaded(request, current, result);
    }

    pub(in crate::tui) fn request_dsh_commands(&mut self, picker: Option<u64>) -> bool {
        let Some(dsh) = self.dsh.as_ref().filter(|dsh| dsh.is_typert()) else {
            return false;
        };
        let Some(session) = dsh.current_session() else {
            return false;
        };
        dsh.send_task(DshTask::Commands {
            session: session.to_owned(),
            generation: dsh.generation,
            target: picker.map_or(CommandCatalogTarget::Help, CommandCatalogTarget::Picker),
        });
        true
    }

    pub(in crate::tui) fn send_dsh_command(&mut self, line: String, draft: Option<u64>) {
        let Some(dsh) = self
            .dsh
            .as_ref()
            .filter(|dsh| dsh.connected && dsh.is_typert())
        else {
            self.keep_dsh_command_draft(&line, draft);
            self.flash_message(UiMessage::new("tui.dsh_connecting"));
            return;
        };
        let Some(session) = dsh.current_session() else {
            self.keep_dsh_command_draft(&line, draft);
            self.flash_message(UiMessage::new("tui.dsh_no_session"));
            return;
        };
        dsh.send_task(DshTask::Command {
            session: session.to_owned(),
            generation: dsh.generation,
            line,
            draft,
        });
    }

    pub(super) fn dsh_commands_loaded(
        &mut self,
        session: &str,
        generation: u64,
        target: CommandCatalogTarget,
        result: Result<Catalog, DshApiError>,
    ) {
        if !self.matches_dsh_command_context(session, generation) {
            return;
        }
        if let CommandCatalogTarget::Palette(request) = target {
            if let Some(palette) = self
                .p1
                .command_palette
                .as_mut()
                .filter(|palette| palette.dsh_catalog_request == Some(request))
            {
                palette.dsh_catalog_request = None;
                if let Ok(catalog) = result {
                    palette.add_dsh_commands(catalog.commands);
                }
            }
            return;
        }
        let mut help = dsh_help_commands(self.locale);
        if let Ok(catalog) = &result {
            help.extend(
                catalog
                    .commands
                    .iter()
                    .filter(|command| !dsh_client_command(&command.name))
                    .map(|command| CommandInfo {
                        name: command.name.clone(),
                        aliases: Vec::new(),
                        description: command.description.clone(),
                        group: crate::command::CommandGroup::Conversation,
                    }),
            );
        }
        if let CommandCatalogTarget::Picker(request) = target {
            self.dsh_picker_loaded(request, result, &dsh_help_commands(self.locale));
        } else if self
            .info_dialog
            .as_ref()
            .is_some_and(|dialog| matches!(dialog.kind, InfoDialogKind::Help))
        {
            self.discovery.help_commands = help;
            if let Err(error) = result {
                self.flash_status(error.to_string());
            }
        }
    }

    pub(super) fn dsh_command_finished(
        &mut self,
        session: &str,
        generation: u64,
        line: String,
        draft: Option<u64>,
        result: Result<Submission, DshApiError>,
    ) {
        if !self.matches_dsh_command_context(session, generation) {
            return;
        }
        match result {
            Ok(Submission::Executed(execution)) => match execution.result {
                CommandOutcome::Success { text: Some(text) } => self.flash_status(text),
                CommandOutcome::Error { text } => self.flash_status(text),
                CommandOutcome::Success { text: None } => {}
            },
            Ok(Submission::SkillAccepted) => {
                self.p1.early_abort.arm(line);
                self.flash_message(UiMessage::new("tui.sending_progress"));
            }
            Ok(Submission::Unknown) => {
                self.keep_dsh_command_draft(&line, draft);
                self.flash_message(
                    UiMessage::new("tui.message_value_is_not_available_in_clat_dsh_mode").arg(
                        "other",
                        line.split_whitespace()
                            .next()
                            .unwrap_or("")
                            .trim_start_matches('/'),
                    ),
                );
            }
            Err(error) => {
                self.keep_dsh_command_draft(&line, draft);
                self.flash_status(error.to_string());
            }
        }
    }

    fn matches_dsh_command_context(&self, session: &str, generation: u64) -> bool {
        self.dsh.as_ref().is_some_and(|dsh| {
            dsh.generation == generation && dsh.current_session() == Some(session)
        })
    }

    fn keep_dsh_command_draft(&mut self, line: &str, draft: Option<u64>) {
        if draft == Some(self.input.generation()) && self.input.text().is_empty() {
            self.input.insert_str(line);
        }
    }
}

pub(in crate::tui) fn dsh_client_command(name: &str) -> bool {
    matches!(
        name,
        "quit"
            | "exit"
            | "new"
            | "resume"
            | "fork"
            | "attach-file"
            | "questions"
            | "account"
            | "presets"
            | "host-settings"
            | "host-models"
            | "mcp"
            | "jobs"
            | "schedule"
            | "plugin"
            | "web"
            | "skill"
            | "skills"
            | "rename"
            | "model"
            | "perm"
            | "clear"
            | "help"
    )
}
