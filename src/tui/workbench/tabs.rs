use super::*;
pub(super) const TABS: [&str; 8] = [
    "tui.workbench_rounds",
    "tui.workbench_queue",
    "tui.workbench_allowance",
    "tui.workbench_workflow",
    "tui.workbench_git",
    "tui.workbench_operations",
    "tui.rewind_title",
    "tui.workbench_subagents",
];
/// 右侧伴读工作区常驻四视图（短标签键 → 全局 Workbench 索引）。
pub(super) const INSPECTOR_TABS: [(&str, usize); 4] = [
    ("tui.inspector_tab_turns", 0), // 轮次
    ("tui.inspector_tab_plan", 3),  // 计划
    ("tui.inspector_tab_git", 4),   // 变更
    ("tui.inspector_tab_quota", 2), // 额度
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
            Self::Subagents | Self::SubagentDetail | Self::SubagentCancel => 7,
        }
    }

    /// 仅四个高频伴读视图允许停靠右栏；队列/审计/回退/子代理固定以宽敞居中模态呈现。
    pub(in crate::tui) fn is_inspector_tab(self) -> bool {
        matches!(
            self,
            Self::Rounds | Self::Workflow | Self::WorkflowDetail | Self::Git | Self::Allowance
        )
    }

    pub(super) fn inspector_slot(self) -> Option<usize> {
        let tab = self.tab();
        INSPECTOR_TABS.iter().position(|(_, idx)| *idx == tab)
    }
}
impl Workbench {
    pub(in crate::tui) fn is_inspector_tab(&self) -> bool {
        self.view.is_inspector_tab()
    }

    pub(super) fn tab_locked(&self) -> bool {
        matches!(self.view, View::QueueDelete | View::SubagentCancel)
            || (matches!(self.view, View::Operations) && self.operations.detail)
    }

    pub(super) fn tab_switching_allowed(&self) -> bool {
        !self.tab_locked() && !(matches!(self.view, View::Rewind) && self.rewind.busy())
    }
}
impl App {
    pub(in crate::tui) fn workbench_rounds_pending(&self) -> bool {
        (self.workbench_docked() || self.workbench_is_modal())
            && self
                .workbench
                .as_ref()
                .is_some_and(|view| view.rounds_pending)
    }

    pub(in crate::tui) fn prepare_workbench_rounds(&mut self) {
        if self.workbench_rounds_pending()
            && let Some(view) = self.workbench.as_mut().filter(|view| view.rounds_pending)
        {
            view.rounds = self.conversation.round_summaries();
            view.rounds_pending = false;
        }
    }

    /// 加载更早历史或新增对话轮次后同步右侧“轮次”列表，并尽量保住当前选中轮次不跳位。
    pub(in crate::tui) fn sync_workbench_rounds(&mut self) {
        let Some(view) = self
            .workbench
            .as_mut()
            .filter(|view| matches!(view.view, View::Rounds))
        else {
            return;
        };
        let selected_id = view.rounds.get(view.selection).map(|round| round.identity);
        let rounds = self.conversation.round_summaries();
        let next_selection = selected_id
            .and_then(|id| rounds.iter().position(|round| round.identity == id))
            .unwrap_or_else(|| view.selection.min(rounds.len().saturating_sub(1)));
        view.rounds = rounds;
        view.rounds_pending = false;
        view.selection = next_selection;
    }

    pub(in crate::tui) fn select_workbench_tab(&mut self, index: usize) {
        if self
            .workbench
            .as_ref()
            .is_some_and(|w| !w.tab_switching_allowed())
        {
            return;
        }
        if index >= TABS.len() || (index > 0 && self.dsh.is_some()) {
            return;
        }
        if self
            .workbench
            .as_ref()
            .is_some_and(|view| view.view.tab() == index)
        {
            self.focus_workbench();
            return;
        }
        if let Some(w) = self.workbench.as_ref()
            && matches!(w.view, View::Rewind)
        {
            self.preserve_rewind_draft();
        }
        self.workbench = Some(Workbench::default());
        self.focus_workbench();
        match index {
            0 => {
                let view = self.workbench.as_mut().unwrap();
                if let Some(rounds) = self.conversation.ready_round_summaries() {
                    view.rounds = rounds;
                } else {
                    view.rounds_pending = true;
                }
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
            6 => self.open_rewind(),
            _ => self.open_workbench_subagents(),
        }
    }
    pub(super) fn workbench_tab_key(&mut self, key: KeyEvent) -> bool {
        let Some(view) = self.workbench.as_ref() else {
            return false;
        };
        let Some(slot) = view.view.inspector_slot() else {
            return false;
        };
        let count = if self.dsh.is_some() {
            1
        } else {
            INSPECTOR_TABS.len()
        };
        if count < 2 || !view.tab_switching_allowed() {
            return false;
        }
        let list = match view.view {
            View::WorkflowDetail => false,
            View::Git => !view.git.detail(),
            _ => true,
        };
        let next_slot = match key.code {
            KeyCode::Tab if key.modifiers.contains(KeyModifiers::SHIFT) => {
                (slot + count - 1) % count
            }
            KeyCode::Tab => (slot + 1) % count,
            KeyCode::BackTab => (slot + count - 1) % count,
            KeyCode::Left if list => (slot + count - 1) % count,
            KeyCode::Right if list => (slot + 1) % count,
            KeyCode::Char(c @ '1'..='4') if list && key.modifiers.is_empty() => {
                c as usize - '1' as usize
            }
            _ => return false,
        };
        if next_slot != slot {
            self.select_workbench_tab(INSPECTOR_TABS[next_slot].1);
        }
        true
    }

    /// 渲染单行四标签伴读头；`rule_area` 非空时在选中标签正下方画极细指示线。
    pub(super) fn paint_inspector_tabs(
        &mut self,
        frame: &mut Frame,
        tabs_area: Rect,
        rule_area: Rect,
        focused: bool,
    ) {
        if tabs_area.is_empty() {
            return;
        }
        let Some(current) = self.workbench.as_ref().map(|w| w.view.tab()) else {
            return;
        };
        let count = if self.dsh.is_some() {
            1
        } else {
            INSPECTOR_TABS.len()
        };
        let items = &INSPECTOR_TABS[..count];
        let gap = inspector_tab_gap(items, self.locale, usize::from(tabs_area.width));
        let p = theme::current();
        let mut spans = Vec::new();
        let mut x = tabs_area.x;
        let mut active_span = None;
        for (idx, &(key, tab_index)) in items.iter().enumerate() {
            if idx > 0 && x < tabs_area.right() {
                let g = gap.min(usize::from(tabs_area.right() - x));
                spans.push(Span::raw(" ".repeat(g)));
                x += g as u16;
            }
            let remaining = usize::from(tabs_area.right().saturating_sub(x));
            if remaining == 0 {
                break;
            }
            let title = truncate_display_width(self.locale.text(key), remaining);
            let w = (title.width() as u16).min(tabs_area.right() - x);
            let hit = Rect::new(x, tabs_area.y, w, 1);
            let hovered = self
                .layout
                .pointer
                .is_some_and(|(px, py)| hit.contains((px, py).into()));
            if tab_index == current {
                active_span = Some((x, w));
            }
            self.layout.tabs.push((hit, tab_index));
            spans.push(Span::styled(
                title,
                inspector_tab_style(&p, tab_index == current, focused, hovered),
            ));
            x += w;
        }
        frame.render_widget(Line::from(spans), tabs_area);
        if !rule_area.is_empty()
            && let Some((ax, aw)) = active_span
            && aw > 0
        {
            let rule_fg = if focused { p.accent_brand } else { p.gray_dim };
            let glyph = glyphs::choose("─", "-");
            frame.render_widget(
                Span::styled(glyph.repeat(usize::from(aw)), Style::default().fg(rule_fg)),
                Rect::new(ax, rule_area.y, aw, 1),
            );
        }
    }
}

fn inspector_tab_gap(items: &[(&str, usize)], locale: LocaleContext, budget: usize) -> usize {
    let text_w: usize = items.iter().map(|(key, _)| locale.text(key).width()).sum();
    let gaps = items.len().saturating_sub(1);
    if gaps == 0 || text_w + gaps * 2 <= budget {
        2
    } else {
        1
    }
}

fn inspector_tab_style(p: &theme::Palette, selected: bool, focused: bool, hovered: bool) -> Style {
    if selected {
        if focused {
            Style::default()
                .fg(p.accent_brand)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(p.text_secondary)
        }
    } else if hovered {
        Style::default().fg(p.text_primary)
    } else if focused {
        p.dim()
    } else {
        theme::style(theme::Role::Faint)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clat_core::client_ports::presentation::Locale;

    #[test]
    fn inspector_tabs_fit_single_row_in_all_three_locales_at_min_dock_width() {
        // 最小右栏宽度 36 列：扣左竖线 1 + 左右呼吸 4 + 右端关闭按钮 4 = 27 列可用。
        let min_tab_budget = 27usize;
        for locale in [Locale::English, Locale::Simplified, Locale::Traditional] {
            let ctx = LocaleContext::new(locale);
            let gap = inspector_tab_gap(&INSPECTOR_TABS, ctx, min_tab_budget);
            let text_w: usize = INSPECTOR_TABS
                .iter()
                .map(|(key, _)| {
                    let text = ctx.text(key);
                    assert!(!text.contains('…'), "tab label must be short: {text}");
                    text.width()
                })
                .sum();
            let total = text_w + (INSPECTOR_TABS.len() - 1) * gap;
            assert!(
                total <= min_tab_budget,
                "{locale:?} tabs width {total} exceeds min dock budget {min_tab_budget}"
            );
        }
    }
}
