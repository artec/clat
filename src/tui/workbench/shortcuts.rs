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
            return vec![(TABS[0], rounds)];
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
            (
                TABS[3],
                hints(&[
                    OPEN,
                    SELECT,
                    BACK,
                    PAGE,
                    CLOSE,
                    ("Tab", "tui.shortcuts_tab"),
                ]),
            ),
            (
                TABS[4],
                hints(&[
                    OPEN,
                    SELECT,
                    BACK,
                    PAGE,
                    CLOSE,
                    ("Tab", "tui.shortcuts_tab"),
                ]),
            ),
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
        ]
    }

    pub(in crate::tui) fn workbench_shortcuts(&self) -> Vec<Hint> {
        let Some(workbench) = &self.workbench else {
            return Vec::new();
        };
        let mut items = match workbench.view {
            View::Rounds => list(
                !workbench.rounds.is_empty(),
                ("Enter", "tui.shortcuts_jump"),
            ),
            View::Queue => list(!workbench.queue.is_empty(), OPEN),
            View::Allowance => hints(&[("↑/↓", "tui.key_scroll"), CLOSE]),
            View::Workflow => list(!workbench.workflow_entries.is_empty(), OPEN),
            View::WorkflowDetail => hints(&[BACK, PAGE]),
            View::QueueDetail => queue_detail(workbench.queue_remove_selected),
            View::QueueDelete => queue_delete_hints(),
            View::Git => workbench.git.shortcut_hints(),
            View::Operations => workbench.operations.shortcut_hints(),
            View::Rewind => workbench.rewind.shortcut_hints(),
        };
        let can_switch = self.dsh.is_none() && workbench.tab_switching_allowed();
        if can_switch {
            items.push(hint("Tab", "tui.shortcuts_tab"));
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
