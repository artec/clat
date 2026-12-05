use super::*;

const INSTALLED_ACTIONS: &[(&str, &str)] = &[
    ("e", "web.enable"),
    ("u", "web.update"),
    ("c", "web.configure"),
    ("b", "tui.shortcuts_plugin_rollback"),
    ("d", "web.disable"),
    ("x", "web.uninstall"),
];

impl App {
    pub(in crate::tui) fn plugin_shortcut_hints(&self) -> Vec<crate::tui::shortcuts_bar::Hint> {
        use crate::tui::shortcuts_bar::{hint, hints};
        let Some(dialog) = &self.plugins.dialog else {
            return Vec::new();
        };
        if dialog.pending {
            return hints(&[("Esc", "tui.shortcuts_close")]);
        }
        if dialog.searching {
            return hints(&[
                ("Enter", "tui.shortcuts_keep_filter"),
                ("Esc", "tui.shortcuts_close"),
            ]);
        }
        match dialog.view {
            View::BuiltinLeave => hints(&[
                ("k", "tui.shortcuts_keep"),
                ("d", "tui.shortcuts_discard"),
                ("Esc", "tui.shortcuts_back"),
            ]),
            View::Config => hints(&[
                ("Enter", "tui.shortcuts_back"),
                ("Shift+Enter", "tui.key_newline"),
                ("Esc", "tui.shortcuts_discard"),
            ]),
            View::Remove => hints(&[("y", "tui.shortcuts_remove"), ("Esc", "tui.shortcuts_back")]),
            View::Review => {
                let mut items = hints(&[("Esc", "tui.shortcuts_back")]);
                if dialog.can_commit() {
                    items.insert(0, hint("Enter", "tui.shortcuts_execute"));
                }
                if dialog.total > dialog.page {
                    items.insert(0, hint("PgUp/PgDn", "tui.shortcuts_page"));
                }
                if dialog.total > 0 && dialog.reviewed >= dialog.total {
                    items.push(hint("Space", "tui.shortcuts_allow"));
                }
                items
            }
            _ => dialog.browse_shortcut_hints(),
        }
    }

    pub(in crate::tui) fn plugin_reference_hints(&self) -> Vec<crate::tui::shortcuts_bar::Hint> {
        crate::tui::shortcuts_bar::hints(INSTALLED_ACTIONS)
    }
}

impl PluginDialog {
    fn browse_shortcut_hints(&self) -> Vec<crate::tui::shortcuts_bar::Hint> {
        use crate::tui::shortcuts_bar::{hint, hints};
        let mut items = hints(&[
            ("Tab", "tui.shortcuts_tab"),
            ("/", "tui.shortcuts_query"),
            ("Esc", "tui.shortcuts_close"),
            ("r", "tui.shortcuts_refresh"),
        ]);
        let rows = self.rows();
        if rows.len() > 1 {
            items.insert(0, hint("↑/↓", "tui.shortcuts_select"));
        }
        if rows.get(self.selected).is_some() {
            match self.view {
                View::Market => items.insert(0, hint("Enter", "tui.shortcuts_review")),
                View::Installed => items.extend(hints(INSTALLED_ACTIONS)),
                _ => {}
            }
        }
        if self.view == View::Builtins && self.builtin.available && self.builtin.base.is_some() {
            if !self.builtin.review {
                items.push(hint("p", "extension.config_preview"));
                if self.builtin.preview.is_some() {
                    items.insert(0, hint("s", "extension.config_save"));
                }
            }
            if self.builtin.dirty() {
                items.push(hint("d", "extension.config_discard"));
            }
            items.push(hint("a", "extension.config_recheck"));
        }
        items
    }
}

impl App {
    pub(in crate::tui) fn plugin_key(&mut self, key: KeyEvent) -> bool {
        let Some(dialog) = self.plugins.dialog.as_mut() else {
            return false;
        };
        dialog.expire();
        if !dialog.pending && !dialog.searching && self.builtin_key(key) {
            return true;
        }
        let dialog = self.plugins.dialog.as_mut().unwrap();
        if key.code == KeyCode::Esc {
            if dialog.view == View::Config {
                dialog.config.clear();
                dialog.view = View::Review;
            } else if matches!(dialog.view, View::Review | View::Remove) {
                dialog.clear_review();
                dialog.remove = None;
                dialog.view = View::Installed;
            } else if dialog.builtin.dirty() {
                dialog.view = View::BuiltinLeave;
            } else {
                self.close_plugin_dialog();
            }
            return true;
        }
        if dialog.pending {
            return true;
        }
        if dialog.view == View::Config || dialog.searching {
            if dialog.view == View::Config
                && key.code == KeyCode::Enter
                && key.modifiers == KeyModifiers::SHIFT
            {
                bounded_insert(&mut dialog.config, "\n");
            } else if key.code == KeyCode::Enter {
                dialog.searching = false;
                if dialog.view == View::Config {
                    dialog.view = View::Review;
                }
            } else {
                edit(
                    if dialog.view == View::Config {
                        &mut dialog.config
                    } else {
                        &mut dialog.query
                    },
                    key,
                );
            }
            dialog.selected = 0;
            return true;
        }
        if dialog.view == View::Review {
            self.plugin_review_key(key);
            return true;
        }
        if dialog.view == View::Remove {
            if key.code == KeyCode::Char('y') && key.modifiers.is_empty() {
                self.remove_plugin();
            }
            return true;
        }
        self.plugin_browse_key(key);
        true
    }
    pub(super) fn plugin_review_key(&mut self, key: KeyEvent) {
        let dialog = self.plugins.dialog.as_mut().unwrap();
        match key.code {
            KeyCode::Down => {
                dialog.scroll = (dialog.scroll + 1).min(dialog.total.saturating_sub(dialog.page))
            }
            KeyCode::Up => dialog.scroll = dialog.scroll.saturating_sub(1),
            KeyCode::PageDown => {
                dialog.scroll =
                    (dialog.scroll + dialog.page).min(dialog.total.saturating_sub(dialog.page))
            }
            KeyCode::PageUp => dialog.scroll = dialog.scroll.saturating_sub(dialog.page),
            KeyCode::Char(' ')
                if key.modifiers.is_empty()
                    && dialog.reviewed >= dialog.total
                    && dialog.total > 0 =>
            {
                dialog.accepted = !dialog.accepted
            }
            KeyCode::Char('c')
                if key.modifiers.is_empty()
                    && dialog.review.as_ref().is_some_and(|ticket| {
                        matches!(
                            ticket.review["action"].as_str(),
                            Some("install" | "update" | "configure")
                        )
                    }) =>
            {
                dialog.accepted = false;
                dialog.view = View::Config;
            }
            KeyCode::Enter if key.modifiers.is_empty() => self.commit_plugin_review(),
            _ => {}
        }
    }
    pub(super) fn plugin_browse_key(&mut self, key: KeyEvent) {
        let dialog = self.plugins.dialog.as_mut().unwrap();
        let count = dialog.rows().len();
        match key.code {
            KeyCode::Down => dialog.selected = (dialog.selected + 1).min(count.saturating_sub(1)),
            KeyCode::Up => dialog.selected = dialog.selected.saturating_sub(1),
            KeyCode::Char('/') => dialog.searching = true,
            KeyCode::Tab if dialog.view == View::Builtins && dialog.builtin.dirty() => {
                dialog.view = View::BuiltinLeave;
            }
            KeyCode::Tab => {
                dialog.view = match dialog.view {
                    View::Installed => View::Builtins,
                    View::Builtins => View::Market,
                    _ => View::Installed,
                };
                dialog.selected = 0;
                dialog.query.clear();
                let market = dialog.view == View::Market;
                self.request_plugin_list(market);
            }
            KeyCode::Char('v') if dialog.view == View::Market => {
                dialog.market_generation = if dialog.market_generation == 1 { 2 } else { 1 };
                self.request_plugin_list(true);
            }
            KeyCode::Char('r') => {
                let market = dialog.view == View::Market;
                self.request_plugin_list(market);
            }
            KeyCode::Enter | KeyCode::Char('i') if dialog.view == View::Market => {
                self.request_plugin_review("install")
            }
            KeyCode::Char('u') if dialog.view == View::Installed => {
                self.request_plugin_review("update")
            }
            KeyCode::Char('e') if dialog.view == View::Installed => {
                self.request_plugin_review("enable")
            }
            KeyCode::Char('c') if dialog.view == View::Installed => {
                self.request_plugin_review("configure")
            }
            KeyCode::Char('b') if dialog.view == View::Installed => {
                self.request_plugin_review("rollback")
            }
            KeyCode::Char('d' | 'x') if dialog.view == View::Installed => {
                if let Some(row) = dialog.selected() {
                    dialog.remove = Some((label(&row, "id"), key.code == KeyCode::Char('x')));
                    dialog.view = View::Remove;
                }
            }
            _ => {}
        }
    }
    pub(in crate::tui) fn plugin_paste(&mut self, text: &str) -> bool {
        let Some(dialog) = self.plugins.dialog.as_mut() else {
            return false;
        };
        if !dialog.pending {
            if dialog.view == View::Config {
                bounded_insert(&mut dialog.config, text);
            } else if dialog.searching {
                bounded_insert(&mut dialog.query, text);
            }
        }
        true
    }
}

fn bounded_insert(buffer: &mut InputBuffer, text: &str) {
    if buffer.text().len().saturating_add(text.len()) <= 64 * 1024 {
        buffer.insert_str(text);
    }
}
fn edit(buffer: &mut InputBuffer, key: KeyEvent) {
    match key.code {
        KeyCode::Backspace => buffer.backspace(),
        KeyCode::Delete => buffer.delete(),
        KeyCode::Left => buffer.left(),
        KeyCode::Right => buffer.right(),
        KeyCode::Home => buffer.home(),
        KeyCode::End => buffer.end(),
        KeyCode::Char('u') if key.modifiers == KeyModifiers::CONTROL => buffer.clear(),
        KeyCode::Char(c)
            if !key
                .modifiers
                .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT | KeyModifiers::SUPER) =>
        {
            bounded_insert(buffer, &c.to_string())
        }
        _ => {}
    }
}
