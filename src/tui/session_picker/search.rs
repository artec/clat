use super::*;
use crate::dsh::files::SearchResults;
use crossterm::event::KeyModifiers;

pub(super) enum State {
    Pending(uuid::Uuid),
    Failed,
    Disabled,
    Results {
        snippets: Vec<String>,
        has_more: bool,
    },
}

impl SessionPicker {
    pub(super) fn handle_dsh_search_key(&mut self, key: KeyEvent) -> Option<ResumeAction> {
        let dsh = self.dsh.as_mut()?;
        let search = key.code == KeyCode::F(3)
            || (key.code == KeyCode::Enter && key.modifiers.contains(KeyModifiers::CONTROL));
        if !search || !self.filtering || self.filter.trim().is_empty() {
            return None;
        }
        let query = self.filter.trim().to_owned();
        let request = uuid::Uuid::new_v4();
        dsh.search = Some(State::Pending(request));
        dsh.rows.clear();
        self.selected = 0;
        self.filtering = false;
        self.archive_confirmation = None;
        Some(ResumeAction::SearchDsh { request, query })
    }

    pub(in crate::tui) fn dsh_search_pending(&self) -> bool {
        self.dsh
            .as_ref()
            .is_some_and(|data| matches!(data.search, Some(State::Pending(_))))
    }

    pub(in crate::tui) fn accept_dsh_search(
        &mut self,
        request: uuid::Uuid,
        result: Result<SearchResults, bool>,
    ) {
        let Some(dsh) = self.dsh.as_mut() else { return };
        if !matches!(dsh.search, Some(State::Pending(active)) if active == request) {
            return;
        }
        let result = match result {
            Ok(result) => result,
            Err(disabled) => {
                dsh.search = Some(if disabled {
                    State::Disabled
                } else {
                    State::Failed
                });
                return;
            }
        };
        for row in result.sessions {
            if !dsh
                .all_rows
                .iter()
                .any(|existing| existing.session_id == row.session_id)
            {
                dsh.all_rows.push(DshResumeRow::from_source(&row));
            }
        }
        let mut snippets = Vec::new();
        for hit in result.items {
            if let Some(index) = dsh
                .all_rows
                .iter()
                .position(|row| row.session_id == hit.session_id)
                && dsh.archived(&hit.session_id) == self.show_archived
            {
                dsh.rows.push(DshPickerRow::Session(index));
                snippets.push(
                    hit.snippet
                        .split_whitespace()
                        .map(|word| {
                            word.chars()
                                .filter(|ch| !ch.is_control())
                                .collect::<String>()
                        })
                        .collect::<Vec<_>>()
                        .join(" "),
                );
            }
        }
        dsh.search = Some(State::Results {
            snippets,
            has_more: result.has_more,
        });
    }

    pub(super) fn draw_dsh_search(
        &self,
        dsh: &DshResumeData,
        lines: &mut Vec<Line<'static>>,
        width: usize,
    ) -> bool {
        let Some(search) = &dsh.search else {
            return false;
        };
        let hint = match search {
            State::Pending(_) => "tui.dsh_session_search_pending",
            State::Failed => "tui.dsh_session_search_failed",
            State::Disabled => "tui.dsh_session_search_disabled",
            State::Results { snippets, has_more } => {
                for (index, snippet) in snippets.iter().enumerate() {
                    let Some(row) = dsh.session_at(index) else {
                        continue;
                    };
                    let title = crate::tui::truncate_display_width(&row.display_title(), width / 3);
                    let detail = format!("{title}  ·  {snippet}");
                    lines.push(super::super::popup::selectable_row(
                        &crate::tui::truncate_display_width(&detail, width.saturating_sub(2)),
                        "",
                        index == self.selected,
                    ));
                }
                if snippets.is_empty() {
                    "tui.dsh_session_search_empty"
                } else if *has_more {
                    "tui.dsh_session_search_more"
                } else {
                    "tui.dsh_session_search_done"
                }
            }
        };
        if lines.is_empty() {
            lines.push(Line::from(self.locale.text(hint)));
        }
        lines.push(Line::from(""));
        lines.push(Line::from(self.locale.text(if dsh.rows.is_empty() {
            "tui.esc_close_527"
        } else {
            hint
        })));
        true
    }
}
