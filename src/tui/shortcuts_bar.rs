//! 情境快捷键条。按键加粗，说明用次要色，窄宽度从低优先级尾部丢掉。
use ratatui::style::Modifier;
use ratatui::text::{Line, Span};
use unicode_width::UnicodeWidthStr;

use super::theme;
mod help;
pub(super) use help::Help;
pub(super) use help::action_hints;
mod surfaces;
pub(super) use surfaces::Surface;
pub(super) use surfaces::hints;

type Group = (&'static str, Vec<Hint>);

const MAX_FOOTER_HINTS: usize = 5;
const HELP_INTRODUCED: &str = "tuiShortcutHelpIntroduced";

#[derive(Default, PartialEq, Eq)]
pub(super) enum HelpIntro {
    Pending,
    Showing,
    #[default]
    Finished,
}

#[derive(Clone)]
pub(super) struct Hint {
    pub(super) key: String,
    pub(super) caption: &'static str,
    alternate: bool,
    emphasized: bool,
}

pub(super) fn hint(key: &str, label: &'static str) -> Hint {
    Hint {
        key: key.to_owned(),
        caption: label,
        alternate: false,
        emphasized: false,
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum ShortcutContext {
    Composer,
    Block,
    Running,
}

struct Capsule {
    key: &'static str,
    label: &'static str,
}

fn capsules(context: ShortcutContext) -> &'static [Capsule] {
    match context {
        ShortcutContext::Composer | ShortcutContext::Running => &[],
        ShortcutContext::Block => &[
            Capsule {
                key: "Enter",
                label: "tui.shortcut_enlarge",
            },
            Capsule {
                key: "c",
                label: "tui.shortcut_copy_block",
            },
            Capsule {
                key: "j/k",
                label: "tui.shortcut_next_block",
            },
            Capsule {
                key: "g/G",
                label: "tui.shortcut_ends",
            },
            Capsule {
                key: "e",
                label: "tui.shortcut_fold",
            },
            Capsule {
                key: "Esc",
                label: "tui.shortcut_focus_input",
            },
        ],
    }
}

pub(super) fn shortcuts_line(
    hints: &[Hint],
    help: Option<&Hint>,
    introduce_help: bool,
    label: impl Fn(&str) -> String,
    width: usize,
) -> (Line<'static>, bool) {
    let mut fitted = Vec::with_capacity(MAX_FOOTER_HINTS);
    let mut used = 0usize;
    for hint in hints {
        let text = label(hint.caption);
        let columns = hint_columns(hint, &text, fitted.is_empty());
        if used + columns <= width {
            fitted.push((hint, text, columns));
            used += columns;
            if fitted.len() == MAX_FOOTER_HINTS {
                break;
            }
        }
    }
    let mut help_visible = false;
    let full = fitted.len() == MAX_FOOTER_HINTS;
    if let Some(help) = help.filter(|_| !full || introduce_help) {
        let caption = label(help.caption);
        let columns = hint_columns(help, &caption, fitted.is_empty());
        let replaceable = if full {
            fitted[MAX_FOOTER_HINTS - 1].2
        } else {
            0
        };
        if columns <= width - used + replaceable {
            if full {
                fitted.pop();
            }
            fitted.push((help, caption, columns));
            help_visible = true;
        }
    }
    let mut spans = Vec::new();
    for (hint, text, _) in fitted {
        if !spans.is_empty() {
            spans.push(Span::raw("  "));
        }
        let accent = theme::style(theme::Role::Success);
        let (key_style, caption_style) = if hint.emphasized {
            (accent, accent)
        } else {
            (theme::style(theme::Role::Bold), theme::current().muted())
        };
        spans.push(Span::styled(
            hint.key.clone(),
            key_style.add_modifier(Modifier::BOLD),
        ));
        spans.push(Span::styled(format!(" {text}"), caption_style));
    }
    (Line::from(spans), help_visible)
}

fn hint_columns(hint: &Hint, caption: &str, first: bool) -> usize {
    hint.key.width() + 1 + caption.width() + if first { 0 } else { 2 }
}

impl super::App {
    pub(super) fn bottom_shortcut_hints(&self) -> Vec<Hint> {
        let mut hints = self.current_help_hints();
        hints.retain(|hint| !hint.alternate);
        hints
    }

    pub(super) fn shortcut_line(&mut self, width: usize) -> Line<'static> {
        let introduce_help = self.shortcut_help_intro != HelpIntro::Finished
            && matches!(
                self.shortcut_surface(),
                Surface::Conversation(ShortcutContext::Composer)
            );
        let help = action_hints(&self.bindings, super::keymap::Action::Help).next();
        let (line, help_visible) = shortcuts_line(
            &self.bottom_shortcut_hints(),
            help.as_ref(),
            introduce_help,
            |key| self.locale.text(key).to_owned(),
            width,
        );
        if introduce_help && help_visible {
            self.record_shortcut_help_intro();
        }
        line
    }

    fn record_shortcut_help_intro(&mut self) {
        if self.shortcut_help_intro == HelpIntro::Pending {
            let _ = self
                .appearance
                .save(serde_json::json!({(HELP_INTRODUCED): true}));
            self.shortcut_help_intro = HelpIntro::Showing;
        }
    }

    pub(super) fn finish_shortcut_help_intro(&mut self) {
        if self.shortcut_help_intro == HelpIntro::Showing {
            self.shortcut_help_intro = HelpIntro::Finished;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn identity(key: &str) -> String {
        key.rsplit('.').next().unwrap_or(key).to_owned()
    }

    fn shortcuts_plain(context: ShortcutContext, width: usize) -> String {
        let hints = help::base_hints(context, &crate::tui::keymap::Bindings::default());
        shortcuts_line(&hints, None, false, identity, width)
            .0
            .spans
            .iter()
            .map(|span| span.content.as_ref())
            .collect()
    }

    #[test]
    fn shortcuts_bar_adapts_to_focus_context_and_truncates_cleanly() {
        let composer = shortcuts_plain(ShortcutContext::Composer, 80);
        let block = shortcuts_plain(ShortcutContext::Block, 80);
        assert!(composer.contains("shortcut_palette"));
        assert!(!composer.contains("Alt+E"));
        assert!(composer.contains("shortcut_resume"));
        assert!(block.contains("shortcut_copy_block"));
        assert_ne!(composer, block);
        let narrow = shortcuts_plain(ShortcutContext::Composer, 12);
        assert!(UnicodeWidthStr::width(narrow.as_str()) <= 12);
        assert!(!narrow.contains('\n'));
        assert!(narrow.contains("workbench"));
        assert!(!narrow.contains("Ctrl+P"));
    }

    #[test]
    fn shortcuts_bar_fits_help_after_the_current_actions() {
        let actions = [hint("A", "send"), hint("B", "quit")];
        let help = hint("F1", "help");
        let (narrow, shown) = shortcuts_line(&actions, Some(&help), false, str::to_owned, 14);
        assert_eq!(narrow.width(), 14);
        assert!(!shown);
        let (_, shown) = shortcuts_line(&actions, Some(&help), false, str::to_owned, 23);
        assert!(shown);
    }
}
