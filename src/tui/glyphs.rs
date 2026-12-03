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
pub(super) fn prompt_arrow() -> &'static str {
    choose("❯ ", "> ")
}
pub(super) fn border_type() -> ratatui::widgets::BorderType {
    if legacy() {
        ratatui::widgets::BorderType::Plain
    } else {
        ratatui::widgets::BorderType::Rounded
    }
}
