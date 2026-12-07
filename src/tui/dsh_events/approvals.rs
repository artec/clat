use super::*;
use crate::tui::{popup, shortcuts_bar};
use ratatui::{Frame, layout::Rect, text::Line, widgets::Paragraph};

pub(super) struct Pending {
    rpc_id: String,
    session: String,
    approval: String,
    tool: String,
    reason: Option<String>,
    scroll: usize,
    max_scroll: usize,
}

impl Pending {
    pub(super) fn new(
        rpc_id: String,
        session: String,
        approval: String,
        tool: String,
        reason: Option<String>,
    ) -> Self {
        Self {
            rpc_id,
            session,
            approval,
            tool,
            reason,
            scroll: 0,
            max_scroll: 0,
        }
    }

    pub(super) fn matches(&self, session: &str, approval: &str) -> bool {
        self.session == session && self.approval == approval
    }
}

impl App {
    pub(in crate::tui) fn dsh_approval_open(&self) -> bool {
        self.dsh
            .as_ref()
            .is_some_and(|dsh| !dsh.approvals.is_empty())
    }

    pub(super) fn dsh_open_approval(&mut self, request: Pending) {
        let Some(dsh) = self.dsh.as_mut() else { return };
        if dsh
            .approvals
            .iter()
            .any(|pending| pending.rpc_id == request.rpc_id)
        {
            return;
        }
        dsh.approvals.push_back(request);
        self.phases.finish();
        self.notify();
        self.flash_message(UiMessage::new("tui.dsh_approval"));
    }

    pub(in crate::tui) fn handle_dsh_approval_key(&mut self, key: KeyEvent) {
        if !key.modifiers.is_empty() {
            return;
        }
        let Some(dsh) = self.dsh.as_mut().filter(|dsh| dsh.connected) else {
            return;
        };
        let Some(pending) = dsh.approvals.front_mut() else {
            return;
        };
        let outcome = match key.code {
            KeyCode::Enter | KeyCode::Char('y') => "allowed-once",
            KeyCode::Esc | KeyCode::Char('n') => "rejected",
            KeyCode::Up | KeyCode::PageUp => {
                pending.scroll = pending.scroll.saturating_sub(1);
                return;
            }
            KeyCode::Down | KeyCode::PageDown => {
                pending.scroll = (pending.scroll + 1).min(pending.max_scroll);
                return;
            }
            _ => return,
        };
        let task = DshTask::Respond {
            rpc_id: pending.rpc_id.clone(),
            result: backend::approval_response(&pending.session, &pending.approval, outcome),
        };
        if dsh.tasks.send(task).is_ok() {
            dsh.approvals.pop_front();
        }
    }

    pub(in crate::tui) fn dsh_approval_shortcut_hints(&self) -> Vec<shortcuts_bar::Hint> {
        shortcuts_bar::hints(&[
            ("Enter/y", "tui.dsh_approval_allow_once"),
            ("Esc/n", "tui.dsh_approval_reject"),
        ])
    }

    pub(in crate::tui) fn draw_dsh_approval(&mut self, frame: &mut Frame, area: Rect) {
        let Some(pending) = self.dsh.as_mut().and_then(|dsh| dsh.approvals.front_mut()) else {
            return;
        };
        let size = popup::DialogSize::Small;
        let width = size.inner_width(area).max(1);
        let tool = self
            .locale
            .render(&clat_core::client_ports::presentation::tool_action(
                &pending.tool,
            ));
        let mut body: Vec<Line<'_>> = popup::wrap_text(&tool, width)
            .into_iter()
            .map(Line::from)
            .collect();
        if let Some(reason) = &pending.reason {
            body.push(Line::default());
            body.extend(popup::wrap_text(reason, width).into_iter().map(Line::from));
        }
        let footer = popup::shortcut_footer(&format!(
            "Enter/y {} · Esc/n {}",
            self.locale.text("tui.dsh_approval_allow_once"),
            self.locale.text("tui.dsh_approval_reject")
        ));
        let layout = size.layout(area, 0, body.len(), 1);
        pending.max_scroll = body.len().saturating_sub(usize::from(layout.body.height));
        pending.scroll = pending.scroll.min(pending.max_scroll);
        self.layout.modal(layout.outer);
        popup::paint_dialog(
            frame,
            layout.outer,
            self.locale.text("tui.dsh_approval_title"),
            false,
        );
        frame.render_widget(
            Paragraph::new(body.into_iter().skip(pending.scroll).collect::<Vec<_>>()),
            layout.body,
        );
        frame.render_widget(Paragraph::new(footer), layout.footer);
    }
}
