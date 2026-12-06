use std::sync::OnceLock;

pub(super) fn legacy() -> bool {
    static LEGACY: OnceLock<bool> = OnceLock::new();
    *LEGACY.get_or_init(|| {
        cfg!(windows)
            && ["WT_SESSION", "TERM_PROGRAM", "ConEmuPID"]
                .iter()
                .all(|k| std::env::var_os(k).is_none())
    })
}
pub(super) fn choose(modern: &'static str, legacy_value: &'static str) -> &'static str {
    if legacy() { legacy_value } else { modern }
}
pub(super) fn selection_bar() -> &'static str {
    choose("▏", "│")
}
pub(super) fn accent_bar() -> &'static str {
    choose("┃", "│")
}
/// Copy control on a focused block. The brackets keep the mark visible.
pub(super) fn copy_icon() -> &'static str {
    choose("[⎘]", "[c]")
}
/// Control that opens the focused block.
pub(super) fn enlarge_icon() -> &'static str {
    choose("[↗]", "[+]")
}
pub(super) fn prompt_arrow() -> &'static str {
    choose("❯ ", "> ")
}
/// Mid-turn steering. A hooked arrow, not the question prompt.
pub(super) fn steer_mark() -> &'static str {
    choose("↳ ", "> ")
}
pub(super) fn scroll_up_arrow() -> &'static str {
    choose("▲", "^")
}
pub(super) fn scroll_down_arrow() -> &'static str {
    choose("▼", "v")
}
pub(super) fn border_type() -> ratatui::widgets::BorderType {
    if legacy() {
        ratatui::widgets::BorderType::Plain
    } else {
        ratatui::widgets::BorderType::Rounded
    }
}
