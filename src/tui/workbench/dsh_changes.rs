use super::*;
use crate::dsh::{
    changes::{File, Query, Reply},
    client::DshApiError,
};
use crate::tui::shortcuts_bar::{Hint, hints};
use std::cell::Cell;

#[derive(Default)]
pub(super) struct State {
    sequence: Option<u64>,
    generation: u64,
    request: String,
    files: Vec<File>,
    selection: usize,
    offset: Cell<usize>,
    diff: Option<String>,
    loading: bool,
    failed: bool,
}

impl State {
    pub(super) fn detail_open(&self) -> bool {
        self.diff.is_some()
    }

    pub(super) fn click_row(&mut self, visible: usize, clicked: usize) {
        if !self.detail_open()
            && !self.loading
            && !self.failed
            && let Some(row) = clicked_row(self.selection, self.files.len(), visible, clicked)
        {
            self.selection = row;
        }
    }

    pub(super) fn scroll(&mut self, delta: isize) {
        if self.detail_open() {
            self.offset
                .set(self.offset.get().saturating_add_signed(delta));
        } else {
            self.selection = scroll_row(self.selection, self.files.len(), delta);
        }
    }

    pub(super) fn shortcut_hints(&self) -> Vec<Hint> {
        use super::shortcuts::{BACK, CLOSE, OPEN, PAGE, SELECT};
        if self.detail_open() {
            hints(&[BACK, PAGE])
        } else {
            hints(&[OPEN, SELECT, ("r", "tui.shortcuts_retry"), CLOSE])
        }
    }

    pub(super) fn lines(
        &self,
        locale: LocaleContext,
        width: usize,
        visible: usize,
    ) -> Vec<Line<'static>> {
        if self.loading || self.failed {
            let key = if self.loading {
                "tui.workbench_loading"
            } else {
                "tui.workbench_unavailable"
            };
            return vec![Line::from(locale.text(key))];
        }
        if let Some(diff) = &self.diff {
            let path = self
                .files
                .get(self.selection)
                .map_or("", |file| file.display.as_str());
            let lines = crate::tui::diff::render_unified_diff(diff, width, locale, path);
            let first = workbench_page_start(&self.offset, lines.len(), visible);
            return lines.into_iter().skip(first).take(visible).collect();
        }
        if self.files.is_empty() {
            return vec![Line::from(locale.text("tui.dsh_changes_empty"))];
        }
        let first = self.selection.saturating_add(1).saturating_sub(visible);
        self.files
            .iter()
            .enumerate()
            .skip(first)
            .take(visible)
            .map(|(index, file)| {
                let text = truncate_display_width(
                    &format!("{}  +{} −{}", file.display, file.added, file.deleted),
                    width.saturating_sub(2),
                );
                popup::selectable_row(&text, "", index == self.selection)
            })
            .collect()
    }
}

impl App {
    pub(in crate::tui) fn refresh_dsh_changes(&mut self) {
        let Some(dsh) = self.dsh.as_ref() else { return };
        if self.workbench.as_ref().is_some_and(|view| {
            view.view == View::DshChanges
                && !view.dsh_changes.detail_open()
                && (view.dsh_changes.sequence != dsh.change_seq
                    || view.dsh_changes.generation != dsh.generation)
        }) {
            self.open_dsh_changes();
        }
    }

    pub(in crate::tui) fn reset_dsh_changes(&mut self) {
        if let Some(view) = self.workbench.as_mut() {
            view.dsh_changes = State::default();
        }
    }

    pub(super) fn open_dsh_changes(&mut self) {
        let Some(dsh) = self.dsh.as_ref() else { return };
        let Some(view) = self.workbench.as_mut() else {
            return;
        };
        view.view = View::DshChanges;
        let mut state = State {
            sequence: dsh.change_seq,
            generation: dsh.generation,
            ..Default::default()
        };
        if let Some(seq) = state.sequence {
            state.request = uuid::Uuid::new_v4().to_string();
            state.loading = true;
            dsh.request_changes(state.request.clone(), Query::Summary { seq });
        }
        view.dsh_changes = state;
    }

    fn open_dsh_change_diff(&mut self) {
        let Some(dsh) = self.dsh.as_ref() else { return };
        let Some(view) = self.workbench.as_mut() else {
            return;
        };
        let state = &mut view.dsh_changes;
        let Some(seq) = state.sequence else { return };
        if state.loading || state.detail_open() || state.selection >= state.files.len() {
            return;
        }
        state.request = uuid::Uuid::new_v4().to_string();
        state.loading = true;
        state.failed = false;
        state.diff = Some(String::new());
        state.offset.set(0);
        dsh.request_changes(
            state.request.clone(),
            Query::Diff {
                seq,
                index: state.selection,
            },
        );
    }

    pub(super) fn handle_dsh_changes_key(&mut self, key: KeyEvent) {
        let Some(view) = self.workbench.as_mut() else {
            return;
        };
        let state = &mut view.dsh_changes;
        match key.code {
            KeyCode::Esc if state.detail_open() => {
                state.request.clear();
                state.diff = None;
                state.failed = false;
                state.loading = false;
                self.refresh_dsh_changes();
            }
            KeyCode::Esc => self.dismiss_workbench(),
            KeyCode::Char('r' | 'R') => self.open_dsh_changes(),
            KeyCode::Enter => self.open_dsh_change_diff(),
            KeyCode::Up | KeyCode::Char('k') => state.scroll(-1),
            KeyCode::Down | KeyCode::Char('j') => state.scroll(1),
            KeyCode::PageUp => state.scroll(-10),
            KeyCode::PageDown => state.scroll(10),
            _ => {}
        }
    }

    pub(in crate::tui) fn dsh_changes_loaded(
        &mut self,
        session: &str,
        generation: u64,
        request: &str,
        result: Result<Reply, DshApiError>,
    ) {
        if !self.dsh.as_ref().is_some_and(|dsh| {
            dsh.current_session() == Some(session) && dsh.generation == generation
        }) {
            return;
        }
        let Some(view) = self
            .workbench
            .as_mut()
            .filter(|view| view.view == View::DshChanges && view.dsh_changes.request == request)
        else {
            return;
        };
        let state = &mut view.dsh_changes;
        state.loading = false;
        match result {
            Ok(Reply::Summary(summary)) => state.files = summary.files,
            Ok(Reply::Diff(diff)) => state.diff = Some(diff),
            Ok(Reply::Binary | Reply::Oversized) => {
                state.diff = Some(self.locale.text("tui.git_diff_unavailable").into());
            }
            Err(error) => {
                state.failed = true;
                if error.code == "http-404" {
                    self.flash_message(UiMessage::new("tui.dsh_changes_expired"));
                } else {
                    self.flash_status(error.to_string());
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dsh_changes_refresh_list_without_replacing_open_diff() {
        let mut app = App::open_dsh(0).expect("DSH test shell");
        let (requests, _request_rx) = std::sync::mpsc::channel();
        let (events, _event_rx) = crate::dsh::backend::event_channel();
        app.dsh = Some(crate::tui::dsh_events::DshState::new(
            0,
            serde_json::json!({}),
            requests,
            events,
        ));
        app.workbench = Some(Workbench {
            view: View::DshChanges,
            dsh_changes: State {
                diff: Some("previous diff".into()),
                ..Default::default()
            },
            ..Default::default()
        });
        app.dsh.as_mut().unwrap().change_seq = Some(7);
        app.refresh_dsh_changes();
        assert_eq!(
            app.workbench.as_ref().unwrap().dsh_changes.diff.as_deref(),
            Some("previous diff")
        );
        app.handle_dsh_changes_key(KeyCode::Esc.into());
        assert_eq!(
            app.workbench.as_ref().unwrap().dsh_changes.sequence,
            Some(7)
        );
        app.dsh.as_mut().unwrap().generation += 1;
        app.refresh_dsh_changes();
        assert_eq!(app.workbench.as_ref().unwrap().dsh_changes.generation, 1);
    }
}
