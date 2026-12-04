//! 情境快捷键条。按键加粗，说明用次要色，窄宽度从低优先级尾部丢掉。
use ratatui::style::Modifier;
use ratatui::text::{Line, Span};
use unicode_width::UnicodeWidthStr;

use super::theme;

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
        ShortcutContext::Composer => &[
            Capsule {
                key: "^P",
                label: "tui.shortcut_palette",
            },
            Capsule {
                key: "Alt+E",
                label: "tui.shortcut_editor",
            },
            Capsule {
                key: "F6",
                label: "tui.workbench",
            },
            Capsule {
                key: "/help",
                label: "tui.shortcut_help",
            },
        ],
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
                key: "Esc",
                label: "tui.shortcut_focus_input",
            },
        ],
        ShortcutContext::Running => &[
            Capsule {
                key: "Esc",
                label: "tui.shortcut_stop",
            },
            Capsule {
                key: "Enter",
                label: "tui.shortcut_steer",
            },
            Capsule {
                key: "^Q",
                label: "tui.shortcut_queue",
            },
        ],
    }
}

pub(super) fn shortcuts_line(
    context: ShortcutContext,
    suggest: bool,
    label: impl Fn(&str) -> String,
    width: usize,
) -> Line<'static> {
    let mut spans = Vec::new();
    let mut used = 0usize;
    let suggestion = (context == ShortcutContext::Composer && suggest).then_some(Capsule {
        key: "Ctrl+G",
        label: "tui.shortcut_suggest",
    });
    for (index, capsule) in capsules(context)
        .iter()
        .chain(suggestion.iter())
        .enumerate()
    {
        let text = label(capsule.label);
        let piece = format!("{} {}", capsule.key, text);
        let gap = if index == 0 { 0 } else { 2 };
        let next = used + gap + UnicodeWidthStr::width(piece.as_str());
        if next > width {
            break;
        }
        if gap > 0 {
            spans.push(Span::raw("  "));
        }
        spans.push(Span::styled(
            capsule.key.to_owned(),
            theme::style(theme::Role::Bold).add_modifier(Modifier::BOLD),
        ));
        spans.push(Span::styled(format!(" {text}"), theme::current().muted()));
        used = next;
    }
    Line::from(spans)
}

pub(super) fn localized_label(
    locale: clat_core::client_ports::presentation::LocaleContext,
    key: &str,
) -> String {
    match key {
        "tui.shortcut_palette" => locale.text("tui.shortcut_palette").to_owned(),
        "tui.shortcut_editor" => locale.text("tui.shortcut_editor").to_owned(),
        "tui.workbench" => locale.text("tui.workbench").to_owned(),
        "tui.shortcut_help" => locale.text("tui.shortcut_help").to_owned(),
        "tui.shortcut_suggest" => locale.text("tui.shortcut_suggest").to_owned(),
        "tui.shortcut_enlarge" => locale.text("tui.shortcut_enlarge").to_owned(),
        "tui.shortcut_copy_block" => locale.text("tui.shortcut_copy_block").to_owned(),
        "tui.shortcut_next_block" => locale.text("tui.shortcut_next_block").to_owned(),
        "tui.shortcut_focus_input" => locale.text("tui.shortcut_focus_input").to_owned(),
        "tui.shortcut_stop" => locale.text("tui.shortcut_stop").to_owned(),
        "tui.shortcut_steer" => locale.text("tui.shortcut_steer").to_owned(),
        "tui.shortcut_queue" => locale.text("tui.shortcut_queue").to_owned(),
        _ => key.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn identity(key: &str) -> String {
        key.rsplit('.').next().unwrap_or(key).to_owned()
    }

    fn shortcuts_plain(context: ShortcutContext, width: usize) -> String {
        shortcuts_line(context, false, identity, width)
            .spans
            .iter()
            .map(|span| span.content.as_ref())
            .collect()
    }

    #[test]
    fn shortcuts_bar_adapts_to_focus_context_and_truncates_cleanly() {
        let composer = shortcuts_plain(ShortcutContext::Composer, 80);
        let block = shortcuts_plain(ShortcutContext::Block, 80);
        let running = shortcuts_plain(ShortcutContext::Running, 80);
        assert!(composer.contains("shortcut_palette"));
        assert!(block.contains("shortcut_copy_block"));
        assert!(running.contains("shortcut_stop"));
        assert_ne!(composer, block);
        assert_ne!(block, running);
        let narrow = shortcuts_plain(ShortcutContext::Composer, 12);
        assert!(UnicodeWidthStr::width(narrow.as_str()) <= 12);
        assert!(!narrow.contains('\n'));
        assert!(narrow.contains("^P") || narrow.is_empty());
    }
}
