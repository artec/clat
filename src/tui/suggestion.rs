//! Non-modal preview ownership shared by standalone and attached terminals.
use super::*;

#[derive(Default)]
pub(super) struct SuggestionState {
    next_request: u64,
    pending: Option<(u64, crate::CancelToken)>,
    generation: u64,
    pub(super) preview: Option<String>,
}

impl Drop for SuggestionState {
    fn drop(&mut self) {
        self.invalidate();
    }
}

impl SuggestionState {
    pub(super) fn pending(&self) -> bool {
        self.pending.is_some()
    }

    pub(super) fn begin(&mut self, generation: u64) -> Option<(u64, crate::CancelToken)> {
        if self.pending() {
            return None;
        }
        self.next_request = self.next_request.wrapping_add(1);
        self.generation = generation;
        self.preview = None;
        let cancel = crate::CancelToken::new();
        self.pending = Some((self.next_request, cancel.clone()));
        Some((self.next_request, cancel))
    }

    pub(super) fn complete(&mut self, request: u64, generation: u64) -> Option<bool> {
        if self.pending.as_ref().map(|(id, _)| *id) != Some(request) {
            return None;
        }
        let (_, cancel) = self.pending.take().expect("matching request");
        Some(self.generation == generation && !cancel.is_cancelled())
    }

    pub(super) fn invalidate(&mut self) {
        self.preview = None;
        if let Some((_, cancel)) = &self.pending {
            cancel.cancel();
        }
        // Keep the slot until its own reply. Editing cannot launch more I/O.
    }
}

impl App {
    pub(super) fn suggestion_unavailable(&self) -> Option<UiMessage> {
        if let Some(native) = &self.native {
            let value = &native.builtin_availability["builtin.utility_model"];
            if value["enabled"] == true {
                return None;
            }
            return serde_json::from_value(value["reason"].clone())
                .ok()
                .or_else(|| Some(UiMessage::new("extension.capability_pending")));
        }
        self.application.as_ref().and_then(|app| {
            app.builtin_availability()
                .get("builtin.utility_model")
                .and_then(|v| v.reason.clone())
        })
    }
    pub(super) fn suggestion_input_title(&self, title: &'static str) -> Line<'static> {
        let mut spans = Vec::new();
        if !title.is_empty() {
            spans.push(Span::raw(format!(" {title} ")));
        }
        if self.running || self.session_id.is_none() || self.dsh.is_some() {
            return Line::from(spans);
        }
        let (label, role) = if self.has_current_suggestion() {
            (self.locale.text("tui.suggest_ready"), theme::Role::Success)
        } else if self.suggestions.pending() {
            (
                self.locale.text("tui.suggest_busy"),
                theme::Role::ModelAccent,
            )
        } else {
            return Line::from(spans);
        };
        let separator = if spans.is_empty() { " " } else { "· " };
        spans.push(Span::styled(separator, theme::style(theme::Role::Faint)));
        spans.push(Span::styled(label, theme::style(role)));
        Line::from(spans)
    }

    pub(super) fn show_suggestion_shortcut(&self) -> bool {
        self.session_id.is_some()
            && self.dsh.is_none()
            && self.event_sender.is_some()
            && self.loading.is_none()
            && !self.run_start_pending
            && !self.input_area.is_empty()
            && !self.discovery_modal_open()
            && self.layout.viewer.is_none()
            && self.workbench.is_none()
            && !self.suggestions.pending()
            && !self.has_current_suggestion()
            && self.suggestion_controls_enabled()
            && self.suggestion_unavailable().is_none()
    }

    fn suggestion_controls_enabled(&self) -> bool {
        if let Some(native) = &self.native {
            native.can_request_suggestion() && native.suggestions_enabled
        } else {
            self.application.as_ref().is_some_and(|app| {
                app.utility_settings_view()
                    .is_ok_and(|settings| settings.suggestions_enabled)
            })
        }
    }

    fn has_current_suggestion(&self) -> bool {
        self.suggestions.preview.is_some() && self.suggestions.generation == self.input.generation()
    }

    pub(super) fn handle_suggestion_trigger_key(&mut self, key: KeyEvent) -> bool {
        let primary = key.modifiers == KeyModifiers::CONTROL
            && matches!(key.code, KeyCode::Char('g') | KeyCode::Char('G'));
        let legacy = key.modifiers == KeyModifiers::ALT
            && matches!(key.code, KeyCode::Char('s') | KeyCode::Char('S'));
        if !primary && !legacy {
            return false;
        }
        if self.dsh.is_some() {
            self.flash_message(UiMessage::new("tui.suggest_dsh"));
        } else if self.native.is_some() {
            self.open_native_suggestion();
        } else {
            let _ = self.start_prompt_suggestion();
        }
        true
    }

    pub(super) fn suggestion_rows(&self) -> usize {
        let rows = super::layout_v2::frame_rows();
        if (1..=super::layout_v2::SHORT_TERMINAL_ROWS).contains(&rows) {
            return 0;
        }
        if self.has_current_suggestion() { 3 } else { 0 }
    }

    pub(super) fn suggestion_lines(&self, width: usize) -> Vec<Line<'static>> {
        if self.suggestion_rows() == 0 {
            return Vec::new();
        }
        let text = self
            .suggestions
            .preview
            .as_deref()
            .expect("current preview");
        let wrapped = wrap_text(text, width);
        let mut lines: Vec<_> = wrapped
            .into_iter()
            .take(2)
            .map(|text| Line::from(Span::styled(text, theme::style(theme::Role::Faint))))
            .collect();
        lines.resize(2, Line::from(""));
        lines.push(Line::from(self.locale.text("tui.suggest_keys")));
        lines
    }

    pub(super) fn invalidate_edited_suggestion(&mut self) {
        if self.suggestions.generation != self.input.generation() {
            self.suggestions.invalidate();
        }
    }

    pub(super) fn finish_suggestion(
        &mut self,
        request: u64,
        valid_identity: bool,
        result: Result<String, String>,
    ) {
        let Some(current_input) = self.suggestions.complete(request, self.input.generation())
        else {
            return;
        };
        if !current_input || !valid_identity || self.running || self.run_start_pending {
            return;
        }
        match result {
            Ok(text) if !text.trim().is_empty() => {
                self.suggestions.preview = Some(text);
                self.flash_message(UiMessage::new("tui.suggest_preview"));
            }
            Ok(_) => self.flash_message(UiMessage::new("tui.suggest_empty")),
            Err(error) => self.flash_message(
                UiMessage::new("tui.message_suggestion_unavailable_value")
                    .arg("error", (error).to_string()),
            ),
        }
    }

    pub(super) fn handle_suggestion_key(&mut self, key: KeyEvent) -> bool {
        if self.suggestions.preview.is_none() {
            return false;
        }
        if self.suggestions.generation != self.input.generation() {
            self.suggestions.invalidate();
            return false;
        }
        if key.code == KeyCode::Esc {
            self.suggestions.preview = None;
            self.flash_message(UiMessage::new("tui.suggest_ignored"));
            return true;
        }
        if key.modifiers == KeyModifiers::CONTROL && key.code == KeyCode::Char('y') {
            let text = self.suggestions.preview.take().expect("preview");
            self.input.clear();
            self.input.insert_str(&text);
            self.flash_message(UiMessage::new("tui.suggest_adopted"));
            return true;
        }
        false
    }
}

#[cfg(all(test, feature = "runtime-tests"))]
mod tests {
    #[test]
    fn short_frames_hide_the_suggestion_preview_without_writing_the_preference() {
        let text = "parity-suggestion-preview";
        let mut short = super::super::snapshot_tests::Harness::trusted("suggest-short", 80, 16);
        short.app.suggestions.preview = Some(text.into());
        short.app.suggestions.generation = short.app.input.generation();
        let hidden = short.draw_projection();
        assert!(!hidden.contains(text), "{hidden}");
        assert!(!short.app.appearance.compact);
        assert_eq!(short.app.suggestion_rows(), 0);

        let mut tall = super::super::snapshot_tests::Harness::trusted("suggest-tall", 80, 40);
        tall.app.suggestions.preview = Some(text.into());
        tall.app.suggestions.generation = tall.app.input.generation();
        let shown = tall.draw_projection();
        assert!(shown.contains(text), "{shown}");
        assert!(!tall.app.appearance.compact);
        assert_eq!(tall.app.suggestion_rows(), 3);
        super::super::layout_v2::note_frame_rows(0);
    }
}
