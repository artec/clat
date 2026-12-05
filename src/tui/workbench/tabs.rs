use super::*;
pub(super) const TABS: [&str; 7] = [
    "tui.workbench_rounds",
    "tui.workbench_queue",
    "tui.workbench_allowance",
    "tui.workbench_workflow",
    "tui.workbench_git",
    "tui.workbench_operations",
    "tui.rewind_title",
];
impl View {
    pub(super) fn tab(self) -> usize {
        match self {
            Self::Rounds => 0,
            Self::Queue | Self::QueueDetail | Self::QueueDelete => 1,
            Self::Allowance => 2,
            Self::Workflow | Self::WorkflowDetail => 3,
            Self::Git => 4,
            Self::Operations => 5,
            Self::Rewind => 6,
        }
    }
}
impl Workbench {
    pub(super) fn tab_locked(&self) -> bool {
        matches!(self.view, View::QueueDelete)
            || (matches!(self.view, View::Operations) && self.operations.detail)
    }

    pub(super) fn tab_switching_allowed(&self) -> bool {
        !self.tab_locked() && !(matches!(self.view, View::Rewind) && self.rewind.busy())
    }
}
impl App {
    pub(in crate::tui) fn select_workbench_tab(&mut self, index: usize) {
        if self
            .workbench
            .as_ref()
            .is_some_and(|w| !w.tab_switching_allowed())
        {
            return;
        }
        if index >= 7 || (index > 0 && self.dsh.is_some()) {
            return;
        }
        if let Some(w) = self.workbench.as_ref()
            && matches!(w.view, View::Rewind)
        {
            self.preserve_rewind_draft();
        }
        self.workbench = Some(Workbench::default());
        match index {
            0 => {
                let width = conversation_wrap_width(self.conversation_area);
                let rounds = self
                    .conversation
                    .round_summaries(width, self.card_visibility);
                self.workbench.as_mut().unwrap().rounds = rounds;
            }
            1 => {
                let queue = self.workbench_queue();
                let w = self.workbench.as_mut().unwrap();
                w.queue = queue;
                w.view = View::Queue;
            }
            2 => self.open_workbench_allowance(),
            3 => self.open_workbench_workflow(),
            4 => self.open_workbench_git(),
            5 => self.open_workbench_operations(),
            _ => self.open_rewind(),
        }
    }
    pub(super) fn workbench_tab_key(&mut self, key: KeyEvent) -> bool {
        let Some(view) = self.workbench.as_ref() else {
            return false;
        };
        let count = if self.dsh.is_some() { 1 } else { 7 };
        if count < 2 || !view.tab_switching_allowed() {
            return false;
        }
        let current = view.view.tab();
        let list = match view.view {
            View::QueueDetail | View::QueueDelete | View::WorkflowDetail | View::Rewind => false,
            View::Git => !view.git.detail(),
            _ => true,
        };
        let dest = match key.code {
            KeyCode::Tab if key.modifiers.contains(KeyModifiers::SHIFT) => {
                (current + count - 1) % count
            }
            KeyCode::Tab => (current + 1) % count,
            KeyCode::BackTab => (current + count - 1) % count,
            KeyCode::Left if list => (current + count - 1) % count,
            KeyCode::Right if list => (current + 1) % count,
            KeyCode::Char(c @ '1'..='7') if list => c as usize - '1' as usize,
            _ => return false,
        };
        if dest != current {
            self.select_workbench_tab(dest)
        }
        true
    }
    pub(super) fn workbench_tab_bar(&mut self, area: Rect) -> Line<'static> {
        let current = self.workbench.as_ref().unwrap().view.tab();
        let count = if self.dsh.is_some() { 1 } else { 7 };
        let p = theme::current();
        let mut spans = Vec::new();
        let mut x = area.x;
        for (i, key) in TABS.iter().take(count).enumerate() {
            let budget = usize::from(area.right() - x) / (count - i);
            let title = truncate_display_width(self.locale.text(key), budget.saturating_sub(1));
            let text = format!("{title} ");
            let w = (text.width() as u16).min(area.right() - x);
            let hit = Rect::new(x, area.y, w, 1);
            x += w;
            self.layout.tabs.push((hit, i));
            spans.push(Span::styled(
                text,
                if i == current {
                    Style::default()
                        .fg(p.accent_brand)
                        .add_modifier(Modifier::UNDERLINED | Modifier::BOLD)
                } else {
                    p.dim()
                },
            ));
        }
        Line::from(spans)
    }
}
