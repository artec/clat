use super::{App, View, tabs::TABS};
use crate::tui::shortcuts_bar::{Hint, hint, hints};

pub(super) const CLOSE: (&str, &str) = ("Esc", "tui.shortcuts_close");
pub(super) const BACK: (&str, &str) = ("Esc", "tui.shortcuts_back");
pub(super) const SELECT: (&str, &str) = ("↑/↓", "tui.shortcuts_select");
pub(super) const OPEN: (&str, &str) = ("Enter", "tui.shortcuts_open");
pub(super) const PAGE: (&str, &str) = ("PgUp/PgDn", "tui.shortcuts_page");

impl App {
    pub(in crate::tui) fn workbench_shortcut_title(&self) -> &'static str {
        self.workbench
            .as_ref()
            .map_or("tui.workbench", |workbench| TABS[workbench.view.tab()])
    }

    pub(in crate::tui) fn workbench_shortcut_reference(&self) -> Vec<(&'static str, Vec<Hint>)> {
        let mut rounds = list(true, ("Enter", "tui.shortcuts_jump"));
        if self.dsh.is_some() {
            rounds.push(hint("Tab", "tui.shortcuts_tab"));
            return vec![
                (TABS[0], rounds),
                ("tui.dsh_queue_title", detail_reference()),
                (TABS[3], detail_reference()),
                ("tui.dsh_changes_title", detail_reference()),
                (
                    "tui.dsh_usage_tab",
                    hints(&[
                        ("↑/↓", "tui.key_scroll"),
                        ("a", "tui.dsh_account_title"),
                        CLOSE,
                    ]),
                ),
            ];
        }
        rounds.push(hint("Tab", "tui.shortcuts_tab"));
        let mut queue = list(true, OPEN);
        queue.extend(queue_detail(false));
        queue.extend(queue_delete_hints());
        queue.push(hint("Tab", "tui.shortcuts_tab"));
        vec![
            (TABS[0], rounds),
            (TABS[1], queue),
            (
                TABS[2],
                hints(&[
                    ("↑/↓", "tui.key_scroll"),
                    CLOSE,
                    ("Tab", "tui.shortcuts_tab"),
                ]),
            ),
            (TABS[3], detail_reference()),
            (TABS[4], detail_reference()),
            (
                TABS[5],
                hints(&[
                    OPEN,
                    SELECT,
                    BACK,
                    PAGE,
                    CLOSE,
                    ("r", "tui.shortcuts_retry"),
                    ("Tab", "tui.shortcuts_tab"),
                ]),
            ),
            (
                TABS[6],
                hints(&[
                    ("Enter", "tui.shortcuts_review"),
                    ("Enter", "tui.shortcuts_rewind"),
                    BACK,
                    ("Shift+Enter", "tui.key_newline"),
                    CLOSE,
                    ("Tab", "tui.shortcuts_tab"),
                ]),
            ),
            (
                TABS[7],
                hints(&[
                    OPEN,
                    SELECT,
                    BACK,
                    PAGE,
                    ("Alt+V", "tui.shortcuts_open"),
                    ("r", "tui.shortcuts_retry"),
                    ("d", "tui.subagent_stop"),
                    ("Tab", "tui.shortcuts_tab"),
                ]),
            ),
        ]
    }

    pub(in crate::tui) fn workbench_shortcuts(&self) -> Vec<Hint> {
        let Some(workbench) = &self.workbench else {
            return Vec::new();
        };
        if self.workbench_docked() {
            return self.docked_workbench_shortcuts(workbench);
        }
        let mut items = match workbench.view {
            View::Rounds => list(
                !workbench.rounds.is_empty(),
                ("Enter", "tui.shortcuts_jump"),
            ),
            View::Queue => list(!workbench.queue.is_empty(), OPEN),
            View::Allowance | View::DshUsage | View::DshAccount => {
                hints(&[("↑/↓", "tui.key_scroll"), CLOSE])
            }
            View::DshChanges => workbench.dsh_changes.shortcut_hints(),
            View::Workflow => list(workbench.workflow_count() > 0, OPEN),
            View::WorkflowDetail => hints(&[BACK, PAGE]),
            View::QueueDetail => queue_detail(workbench.queue_remove_selected),
            View::QueueDelete => queue_delete_hints(),
            View::Git => workbench.git.shortcut_hints(),
            View::Operations => workbench.operations.shortcut_hints(),
            View::Rewind => workbench.rewind.shortcut_hints(),
            View::Subagents => hints(&[
                OPEN,
                SELECT,
                ("r", "tui.shortcuts_retry"),
                ("d", "tui.subagent_stop"),
                CLOSE,
            ]),
            View::SubagentDetail => hints(&[
                PAGE,
                ("Alt+V", "tui.shortcuts_open"),
                ("c", "tui.shortcut_copy_block"),
                BACK,
            ]),
            View::SubagentCancel => hints(&[
                ("←/→", "tui.shortcuts_select"),
                ("Enter", "common.confirm"),
                BACK,
            ]),
        };
        let can_switch = self.dsh.is_none()
            && workbench.view.is_inspector_tab()
            && workbench.tab_switching_allowed();
        if can_switch {
            items.push(hint("Tab", "tui.shortcuts_tab"));
        }
        items
    }

    /// 停靠态右栏底部固定展示「选择 · 打开 · 返回」，主区底栏仅呈其余实用快捷键（零重复）。
    fn docked_workbench_shortcuts(&self, workbench: &super::Workbench) -> Vec<Hint> {
        let mut items = Vec::new();
        if self.dsh.is_none() && workbench.tab_switching_allowed() {
            items.push(hint("Tab", "tui.shortcuts_tab"));
            items.push(hint("1-4", "tui.shortcuts_inspector_num"));
        }
        items.extend(crate::tui::shortcuts_bar::action_hints(
            &self.bindings,
            crate::tui::keymap::Action::DockFocus,
        ));
        items.extend(crate::tui::shortcuts_bar::action_hints(
            &self.bindings,
            crate::tui::keymap::Action::DockToggle,
        ));
        if matches!(workbench.view, View::Git) {
            items.push(hint("b", "tui.git_branches"));
            items.push(hint("h", "tui.git_history"));
            items.push(hint("r", "tui.shortcuts_retry"));
            items.push(hint("w", "worktree.title"));
        } else if matches!(workbench.view, View::Allowance) {
            items.push(hint("r", "tui.shortcuts_retry"));
        }
        items
    }
}

fn queue_delete_hints() -> Vec<Hint> {
    hints(&[
        ("Enter", "tui.shortcuts_remove"),
        ("n", "tui.shortcuts_keep"),
        ("Esc", "tui.shortcuts_back_list"),
    ])
}

fn detail_reference() -> Vec<Hint> {
    hints(&[
        OPEN,
        SELECT,
        BACK,
        PAGE,
        CLOSE,
        ("Tab", "tui.shortcuts_tab"),
    ])
}

fn list(populated: bool, enter: (&str, &'static str)) -> Vec<Hint> {
    if populated {
        hints(&[enter, SELECT, CLOSE])
    } else {
        hints(&[CLOSE])
    }
}

fn queue_detail(remove: bool) -> Vec<Hint> {
    let key = if remove {
        "tui.shortcuts_remove_review"
    } else {
        "tui.shortcuts_recall"
    };
    hints(&[
        ("Enter", key),
        ("←/→", "tui.shortcuts_select"),
        ("Esc", "tui.shortcuts_back_list"),
        PAGE,
    ])
}
