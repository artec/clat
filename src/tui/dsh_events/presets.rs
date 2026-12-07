use super::*;
use crate::dsh::{client::DshApiError, presets::Preset};

impl App {
    pub(super) fn dsh_new_with_preset(&mut self, preset: &str) {
        let Some(dsh) = self.dsh.as_ref() else { return };
        dsh.send_task(DshTask::CreatePreset {
            generation: dsh.generation,
            source: dsh.current_session().map(str::to_owned),
            cwd: dsh.cwd(),
            preset: preset.to_owned(),
        });
        self.flash_message(UiMessage::new("tui.dsh_creating"));
    }
    pub(super) fn dsh_presets_loaded(
        &mut self,
        generation: u64,
        result: Result<Vec<Preset>, DshApiError>,
    ) {
        if !self
            .dsh
            .as_ref()
            .is_some_and(|dsh| dsh.generation == generation)
        {
            return;
        }
        let presets = match result {
            Ok(presets) => presets,
            Err(error) => {
                self.flash_status(error.to_string());
                return;
            }
        };
        let mut text = String::new();
        for preset in presets {
            use std::fmt::Write as _;
            let name = preset.name.as_deref().unwrap_or(&preset.id);
            let marker = if preset.is_default { "✓ " } else { "" };
            let _ = writeln!(text, "{marker}{name}  `/new {}`", preset.id);
            for detail in [preset.description, preset.broken].into_iter().flatten() {
                let _ = writeln!(text, "{detail}");
            }
            text.push('\n');
        }
        if text.is_empty() {
            text.push_str(self.locale.text("tui.workbench_empty"));
        }
        self.layout.viewer = Some(block_viewer::Viewer::open_titled(
            self.locale.text("tui.dsh_agent_presets_title"),
            text,
            self.conversation_scroll_from_bottom,
        ));
    }

    pub(super) fn dsh_preset_created(
        &mut self,
        generation: u64,
        source: Option<String>,
        result: Result<String, DshApiError>,
    ) {
        if !self.dsh.as_ref().is_some_and(|dsh| {
            dsh.generation == generation && dsh.current_session() == source.as_deref()
        }) {
            return;
        }
        match result {
            Ok(session) => self.handle_dsh_reply(TaskReply::Created(session)),
            Err(error) => self.flash_status(error.to_string()),
        }
    }
}
