//! Permission review and transcript previews share one layout and safety path.
use super::*;
use serde_json::Value;

#[cfg(test)]
pub(crate) fn tool_argument_lines(
    tool: &str,
    arguments: &serde_json::Value,
    width: usize,
) -> Option<Vec<Line<'static>>> {
    tool_argument_lines_localized(tool, arguments, width, LocaleContext::default())
}
pub(crate) fn tool_argument_lines_localized(
    tool: &str,
    arguments: &serde_json::Value,
    width: usize,
    locale: LocaleContext,
) -> Option<Vec<Line<'static>>> {
    let object = arguments.as_object()?;
    match tool.rsplit(":host:").next()? {
        "edit_file" => edit_preview(object, width, locale, true),
        "write_file" => write_preview(object, width, locale),
        "run_command" => command_preview(object, width, locale),
        _ => None,
    }
}
fn push_header(lines: &mut Vec<Line<'static>>, title: String, width: usize, style: Style) {
    for logical in crate::tui::diff::visible_text(&title).split('\n') {
        for wrapped in wrap_text(logical, width.saturating_sub(2)) {
            lines.push(Line::from(Span::styled(format!("  {wrapped}"), style)));
        }
    }
}
pub(in crate::tui) fn edit_preview(
    object: &serde_json::Map<String, Value>,
    width: usize,
    locale: LocaleContext,
    review: bool,
) -> Option<Vec<Line<'static>>> {
    let path = object.get("path")?.as_str()?;
    let old = object.get("old_str")?.as_str()?;
    let new = object.get("new_str").and_then(Value::as_str).unwrap_or("");
    let mut lines = Vec::new();
    push_header(
        &mut lines,
        locale.render(&UiMessage::new("tui.preview_edit").arg("path", path)),
        width,
        Style::default()
            .fg(theme::current().path)
            .add_modifier(Modifier::BOLD),
    );
    let render = if review {
        crate::tui::diff::render_edit_review
    } else {
        crate::tui::diff::render_edit_diff
    };
    lines.extend(render(path, old, new, width, locale));
    Some(lines)
}
fn write_preview(
    object: &serde_json::Map<String, Value>,
    width: usize,
    locale: LocaleContext,
) -> Option<Vec<Line<'static>>> {
    let path = object.get("path")?.as_str()?;
    let content = object.get("content")?.as_str()?;
    let mut lines = Vec::new();
    push_header(
        &mut lines,
        locale.render(
            &UiMessage::new("tui.preview_write")
                .arg("path", path)
                .arg("bytes", content.len()),
        ),
        width,
        Style::default()
            .fg(theme::current().path)
            .add_modifier(Modifier::BOLD),
    );
    for logical in crate::tui::diff::visible_text(content).split('\n') {
        for wrapped in wrap_text(logical, width.saturating_sub(2)) {
            lines.push(Line::from(format!("  {wrapped}")));
        }
    }
    Some(lines)
}
fn command_preview(
    object: &serde_json::Map<String, Value>,
    width: usize,
    locale: LocaleContext,
) -> Option<Vec<Line<'static>>> {
    let command = object.get("command")?.as_str()?;
    let timeout = object
        .get("timeout_seconds")
        .and_then(Value::as_u64)
        .unwrap_or(120);
    let network = object
        .get("network")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let sandbox = object
        .get("sandbox")
        .and_then(Value::as_str)
        .unwrap_or("auto");
    let mut lines = Vec::new();
    push_header(
        &mut lines,
        format!("$ {command}"),
        width,
        Style::default().fg(theme::current().command),
    );
    let metadata = locale.render(
        &UiMessage::new("tui.preview_command")
            .arg("timeout", timeout)
            .arg("sandbox", sandbox)
            .arg(
                "network",
                locale.text(if network {
                    "tui.network_requested"
                } else {
                    "tui.network_blocked"
                }),
            ),
    );
    for wrapped in wrap_text(&metadata, width.saturating_sub(2)) {
        lines.push(Line::from(Span::styled(
            format!("  {wrapped}"),
            theme::style(theme::Role::Dim),
        )));
    }
    Some(lines)
}
