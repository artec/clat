use super::*;
pub(super) const DSH_USAGE: usize = 8;
const DSH_CHANGES: usize = 9;

pub(super) const TABS: [&str; 10] = [
    "tui.workbench_rounds",
    "tui.workbench_queue",
    "tui.workbench_allowance",
    "tui.workbench_workflow",
    "tui.workbench_git",
    "tui.workbench_operations",
    "tui.rewind_title",
    "tui.workbench_subagents",
    "tui.dsh_usage_tab",
    "tui.dsh_changes_title",
];
/// 右侧伴读工作区常驻四视图（短标签键 → 全局 Workbench 索引）。
pub(super) const INSPECTOR_TABS: [(&str, usize); 4] = [
    ("tui.inspector_tab_turns", 0), // 轮次
    ("tui.inspector_tab_plan", 3),  // 计划
    ("tui.inspector_tab_git", 4),   // 变更
    ("tui.inspector_tab_quota", 2), // 额度
];
const DSH_INSPECTOR_TABS: [(&str, usize); 4] = [
    ("tui.inspector_tab_turns", 0),
    ("tui.inspector_tab_plan", 3),
    ("tui.dsh_changes_title", DSH_CHANGES),
    ("tui.dsh_usage_tab", DSH_USAGE),
];

impl View {
    pub(super) fn tab(self) -> usize {
        match self {
            Self::Rounds => 0,
            Self::Queue | Self::QueueDetail | Self::QueueDelete => 1,
            Self::Allowance => 2,
            Self::DshUsage | Self::DshAccount => DSH_USAGE,
            Self::DshChanges => DSH_CHANGES,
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
            Self::Rounds
                | Self::Workflow
                | Self::WorkflowDetail
                | Self::Git
                | Self::Allowance
                | Self::DshChanges
                | Self::DshUsage
                | Self::DshAccount
        )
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
    pub(in crate::tui) fn workbench_tab_available(&self, index: usize) -> bool {
        if self.dsh.is_none() {
            return index < DSH_USAGE;
        }
        match index {
            0 => true,
            1 => self.dsh_queue_available(),
            3 => self.dsh_workflow_available(),
            DSH_USAGE | DSH_CHANGES => true,
            7 => self.dsh_projection("subagentCatalog").is_some(),
            _ => false,
        }
    }

    fn inspector_tabs(&self) -> Vec<(&'static str, usize)> {
        let tabs = if self.dsh.is_none() {
            INSPECTOR_TABS
        } else {
            DSH_INSPECTOR_TABS
        };
        tabs.into_iter()
            .filter(|(_, index)| self.workbench_tab_available(*index))
            .collect()
    }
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
        } else {
            return;
        }
        self.sync_workbench_active_round(self.conversation_start);
    }

    /// 将右侧“轮次”选中项与主区当前贴顶提问（活跃轮次）同步。
    /// 仅当主区滚动跨越到新轮次或首次同步时更新，不干扰用户在右侧用 ↑/↓ 手动浏览。
    pub(in crate::tui) fn sync_workbench_active_round(&mut self, start: usize) {
        let Some(view) = self
            .workbench
            .as_mut()
            .filter(|view| matches!(view.view, View::Rounds) && !view.rounds_pending)
        else {
            return;
        };
        let anchors = self.conversation.turn_anchors(self.card_visibility);
        if anchors.is_empty() {
            return;
        }
        let active = anchors
            .partition_point(|anchor| anchor.row <= start)
            .saturating_sub(1);
        let active_id = anchors[active].identity;
        if view.synced_round_identity == Some(active_id) {
            return;
        }
        view.synced_round_identity = Some(active_id);
        if let Some(index) = view
            .rounds
            .iter()
            .position(|round| round.identity == active_id)
        {
            view.selection = index;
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
        if !self.workbench_tab_available(index) {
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
                let ready = self.conversation.ready_round_summaries();
                let mut synced = false;
                if let Some(view) = self.workbench.as_mut() {
                    if let Some(rounds) = ready {
                        view.rounds = rounds;
                        synced = true;
                    } else {
                        view.rounds_pending = true;
                    }
                }
                if synced {
                    self.sync_workbench_active_round(self.conversation_start);
                }
            }
            1 => {
                let queue = self.workbench_queue();
                let w = self.workbench.as_mut().unwrap();
                w.queue = queue;
                w.view = View::Queue;
            }
            DSH_USAGE => self.open_dsh_usage(),
            DSH_CHANGES => self.open_dsh_changes(),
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
        let items = self.inspector_tabs();
        let Some(slot) = items
            .iter()
            .position(|(_, index)| *index == view.view.tab())
        else {
            return false;
        };
        let count = items.len();
        if count < 2 || slot >= count || !view.tab_switching_allowed() {
            return false;
        }
        let list = match view.view {
            View::WorkflowDetail => false,
            View::Git => !view.git.detail(),
            View::DshChanges => !view.dsh_changes.detail_open(),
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
        if next_slot != slot
            && let Some((_, tab)) = items.get(next_slot)
        {
            self.select_workbench_tab(*tab);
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
        let items = self.inspector_tabs();
        let gap = inspector_tab_gap(&items, self.locale, usize::from(tabs_area.width));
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
