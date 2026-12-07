use super::*;

impl App {
    pub(in crate::tui) fn fetch_dsh_skill_preview(&mut self, skill: String, picker: u64) {
        let Some(dsh) = self.dsh.as_ref().filter(|dsh| dsh.connected) else {
            return;
        };
        let Some(session) = dsh.current_session().map(str::to_owned) else {
            return;
        };
        let generation = dsh.generation;
        let events = dsh.events.clone();
        let client = dsh.client.clone();
        self.flash_message(UiMessage::new("tui.workbench_loading"));
        std::thread::spawn(move || {
            let result = crate::dsh::commands::preview_skill(&client, &session, &skill);
            let _ = events.send(DshEvent::Reply(TaskReply::SkillPreview {
                session,
                generation,
                skill,
                picker,
                result,
            }));
        });
    }

    pub(super) fn dsh_skill_preview_loaded(
        &mut self,
        session: &str,
        generation: u64,
        skill: &str,
        picker: u64,
        result: Result<crate::dsh::commands::SkillPreview, crate::dsh::client::DshApiError>,
    ) {
        if !self.dsh.as_ref().is_some_and(|dsh| {
            dsh.connected && dsh.generation == generation && dsh.current_session() == Some(session)
        }) || !self.dsh_skill_preview_matches(skill, picker)
        {
            return;
        }
        match result {
            Ok(preview) => {
                self.discovery.picker = None;
                self.layout.viewer = Some(block_viewer::Viewer::open_titled(
                    format!("/{skill}"),
                    preview.text,
                    self.conversation_scroll_from_bottom,
                ));
                if !preview.eof {
                    self.flash_message(UiMessage::new("tui.dsh_skill_preview_partial"));
                }
            }
            Err(_) => self.flash_message(UiMessage::new("tui.dsh_skill_preview_failed")),
        }
    }
}
