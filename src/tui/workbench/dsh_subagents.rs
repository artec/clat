use super::*;
use crate::dsh::{
    client::DshApiError,
    subagents::{self, Action, Child, Reply},
};

#[derive(Default)]
pub(super) struct State {
    children: Vec<Child>,
    confirm: Option<String>,
    request: Option<(String, String)>,
}

impl App {
    pub(in crate::tui) fn refresh_dsh_subagent_catalog(&mut self) {
        if !self
            .workbench
            .as_ref()
            .is_some_and(|view| view.view.tab() == 7)
        {
            return;
        }
        let children = subagents::catalog(self.dsh_projection("subagentCatalog"));
        let view = self.workbench.as_mut().expect("subagent workbench");
        let selected = view
            .dsh_subagents
            .children
            .get(view.selection)
            .map(|child| &child.id);
        view.selection = selected
            .and_then(|id| children.iter().position(|child| &child.id == id))
            .unwrap_or(0);
        view.dsh_subagents.children = children;
    }

    pub(super) fn handle_dsh_subagent_key(&mut self, key: KeyEvent) -> bool {
        if self.dsh.is_none() {
            return false;
        }
        let Some(view) = self.workbench.as_mut().filter(|view| view.view.tab() == 7) else {
            return false;
        };
        if view.dsh_subagents.request.is_some() && key.code != KeyCode::Esc {
            return true;
        }
        if view.view == View::SubagentCancel {
            if key.code == KeyCode::Enter
                && let Some(id) = view.dsh_subagents.confirm.take()
            {
                view.view = View::Subagents;
                self.submit_dsh_subagent(&id, Action::Interrupt);
            } else if key.code == KeyCode::Esc {
                view.view = View::Subagents;
                view.dsh_subagents.confirm = None;
            }
            return true;
        }
        let selected = view.dsh_subagents.children.get(view.selection);
        match key.code {
            KeyCode::Esc => self.dismiss_workbench(),
            KeyCode::Up => view.selection = view.selection.saturating_sub(1),
            KeyCode::Down => {
                view.selection = scroll_row(view.selection, view.dsh_subagents.children.len(), 1)
            }
            KeyCode::Enter
                if let Some(child) = selected.filter(|child| child.mode != "external") =>
            {
                let id = child.id.clone();
                self.submit_dsh_subagent(&id, Action::History);
            }
            KeyCode::Char('d' | 'D') if let Some(child) = selected => {
                view.dsh_subagents.confirm = Some(child.id.clone());
                view.view = View::SubagentCancel;
            }
            _ => {}
        }
        true
    }

    fn submit_dsh_subagent(&mut self, id: &str, action: Action) {
        let Some(dsh) = self.dsh.as_ref().filter(|dsh| dsh.connected) else {
            return;
        };
        let view = self.workbench.as_mut().expect("subagent workbench");
        let Some(child) = view
            .dsh_subagents
            .children
            .iter()
            .find(|child| child.id == id)
        else {
            return;
        };
        let request = uuid::Uuid::new_v4().to_string();
        view.dsh_subagents.request = Some((
            request.clone(),
            child.label.clone().unwrap_or_else(|| child.id.clone()),
        ));
        dsh.request_dsh_subagent(request, child.clone(), action);
    }

    pub(in crate::tui) fn dsh_subagent_loaded(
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
        let Some(state) = self
            .workbench
            .as_mut()
            .filter(|view| view.view.tab() == 7)
            .map(|view| &mut view.dsh_subagents)
        else {
            return;
        };
        if !state
            .request
            .as_ref()
            .is_some_and(|(pending, _)| pending == request)
        {
            return;
        }
        let (_, title) = state.request.take().expect("matching request");
        match result {
            Ok(Reply::History(text)) => {
                let text = if text.is_empty() {
                    self.locale.text("tui.workbench_empty").into()
                } else {
                    text
                };
                self.layout.viewer = Some(block_viewer::Viewer::open_titled(
                    title,
                    text,
                    self.conversation_scroll_from_bottom,
                ));
            }
            Ok(Reply::Interrupted) => {
                self.flash_message(UiMessage::new("tui.subagent_stop_requested"))
            }
            Err(error) => self.flash_status(error.to_string()),
        }
    }

    pub(super) fn dsh_subagent_lines(
        &self,
        view: &Workbench,
        visible: usize,
    ) -> Vec<Line<'static>> {
        let state = &view.dsh_subagents;
        if state.request.is_some() {
            return vec![Line::from(self.locale.text("tui.workbench_loading"))];
        }
        if let Some(child) = state.confirm.as_deref() {
            let label = state
                .children
                .iter()
                .find(|entry| entry.id == child)
                .and_then(|entry| entry.label.as_deref())
                .unwrap_or(child);
            return vec![
                Line::from(label.to_owned()),
                Line::from(self.locale.text("tui.dsh_subagent_interrupt_confirm")),
            ];
        }
        let start = view.selection.saturating_add(1).saturating_sub(visible);
        state
            .children
            .iter()
            .enumerate()
            .skip(start)
            .take(visible)
            .map(|(index, child)| {
                let label = child.label.as_deref().unwrap_or(&child.id);
                let mode = self.locale.text(match child.mode.as_str() {
                    "one-shot" => "tui.dsh_subagent_one_shot",
                    "continuable" => "tui.dsh_subagent_continuable",
                    "external" => "tui.dsh_subagent_external",
                    _ => "tui.dsh_subagent_unknown",
                });
                popup::selectable_row(label, mode, index == view.selection)
            })
            .collect()
    }
}
