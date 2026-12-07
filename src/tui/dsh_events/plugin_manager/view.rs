use super::*;
use crate::tui::popup::{
    DialogSize, fit_display_width, paint_dialog, selected_window_start, truncate_display_width,
    wrap_dialog_line,
};

impl App {
    pub(in crate::tui) fn draw_dsh_plugin_manager(&mut self, frame: &mut Frame, area: Rect) {
        if self.pending_ask_user.is_some() || self.pending_permission.is_some() {
            return;
        }
        let Some(panel) = self
            .dsh
            .as_ref()
            .and_then(|dsh| dsh.plugin_manager.as_ref())
            .filter(|panel| panel.visible)
        else {
            return;
        };
        let locale = self.locale;
        let size = DialogSize::Detail;
        let width = size.inner_width(area);
        let sections = if panel.entries {
            "tui.dsh_plugin_entries"
        } else {
            "tui.dsh_plugin_bundles"
        };
        let mut head = wrap_dialog_line(Line::raw(locale.text(sections)), width);
        if panel.pending {
            let status = panel
                .install
                .as_ref()
                .and_then(|install| install.status)
                .unwrap_or("tui.workbench_loading");
            head.extend(wrap_dialog_line(Line::raw(locale.text(status)), width));
        } else {
            head.extend(wrapped(&panel.notice, width));
        }
        let (rows, controls) = panel.content(locale, width);
        let footer = wrap_dialog_line(
            Line::styled(locale.text(controls), theme::style(theme::Role::Dim)),
            width,
        );
        let layout = size.layout(area, head.len(), rows.len(), footer.len());
        let height = usize::from(layout.body.height);
        let selected = panel.selected.min(rows.len().saturating_sub(1));
        let start = selected_window_start(selected, rows.len(), height);
        paint_dialog(
            frame,
            layout.outer,
            locale.text("tui.dsh_plugin_title"),
            false,
        );
        self.layout.modal(layout.outer);
        frame.render_widget(Paragraph::new(head), layout.head);
        frame.render_widget(
            Paragraph::new(
                rows.into_iter()
                    .skip(start)
                    .take(height)
                    .collect::<Vec<_>>(),
            ),
            layout.body,
        );
        frame.render_widget(Paragraph::new(footer), layout.footer);
    }

    pub(in crate::tui) fn dsh_plugin_manager_mouse(&mut self, mouse: MouseEvent) -> bool {
        if self.pending_ask_user.is_some()
            || self.pending_permission.is_some()
            || !self.dsh_plugin_manager_open()
        {
            return false;
        }
        let point = (mouse.column, mouse.row);
        let code = match mouse.kind {
            MouseEventKind::Moved => {
                self.layout.pointer = Some(point);
                return true;
            }
            MouseEventKind::Down(MouseButton::Left)
                if self.layout.close.get().contains(point.into()) =>
            {
                KeyCode::Esc
            }
            MouseEventKind::ScrollUp => KeyCode::Up,
            MouseEventKind::ScrollDown => KeyCode::Down,
            _ => return true,
        };
        self.dsh_plugin_manager_key(code.into())
    }
}

impl Panel {
    fn content(&self, locale: LocaleContext, width: usize) -> (Vec<Line<'static>>, &'static str) {
        let (rows, controls) = match &self.mode {
            Mode::Spec(spec) => (
                wrapped(
                    &[
                        locale.text("tui.dsh_plugin_spec").into(),
                        format!("{spec}▏"),
                    ],
                    width,
                ),
                "tui.dsh_plugin_spec_keys",
            ),
            Mode::Confirm(review) => {
                let mut rows = wrap_dialog_line(Line::raw(locale.text(review.label)), width);
                rows.extend(wrapped(&review.values, width));
                (rows, "tui.dsh_plugin_confirm_keys")
            }
            Mode::Detail(text) => (wrapped(text, width), "tui.dsh_plugin_detail_keys"),
            Mode::Versions { versions, .. } => {
                let rows = versions
                    .iter()
                    .enumerate()
                    .map(|(index, version)| {
                        let suffix = if !version.bundle || version.incompatible.is_some() {
                            locale.text("tui.dsh_plugin_incompatible")
                        } else if version.deprecated.is_some() {
                            locale.text("tui.dsh_plugin_deprecated")
                        } else {
                            ""
                        };
                        list_row(
                            &format!("{}  {suffix}", version.version),
                            index == self.selected,
                            width,
                        )
                    })
                    .collect::<Vec<_>>();
                (
                    empty_or(rows, locale.text("tui.dsh_plugin_no_versions")),
                    "tui.dsh_plugin_version_keys",
                )
            }
            Mode::List => {
                let controls = if self.entries {
                    "tui.dsh_plugin_entry_keys"
                } else {
                    "tui.dsh_plugin_bundle_keys"
                };
                (self.list_rows(locale, width), controls)
            }
        };
        (
            rows,
            if self
                .install
                .as_ref()
                .is_some_and(|install| install.can_cancel && !install.cancelling)
            {
                "tui.dsh_plugin_install_pending_keys"
            } else if self.pending {
                "tui.dsh_plugin_pending_keys"
            } else {
                controls
            },
        )
    }

    fn list_rows(&self, locale: LocaleContext, width: usize) -> Vec<Line<'static>> {
        let Some(catalog) = &self.catalog else {
            return Vec::new();
        };
        let language = locale.locale.id();
        let rows = if self.entries {
            catalog
                .entries
                .iter()
                .enumerate()
                .map(|(index, row)| {
                    let mut parts = vec![
                        row.title(language)
                            .unwrap_or(locale.text("tui.dsh_plugin_unnamed")),
                    ];
                    parts.push(entry_state(row, locale));
                    if !row.writable() {
                        parts.push(locale.text("tui.dsh_plugin_read_only"));
                    }
                    list_row(&parts.join("  ·  "), index == self.selected, width)
                })
                .collect()
        } else {
            catalog
                .bundles
                .iter()
                .enumerate()
                .map(|(index, row)| {
                    let mut parts = vec![row.title(language)];
                    parts.extend(row.version.as_deref());
                    let state = if row.error.is_some() {
                        "tui.dsh_plugin_failed"
                    } else if !row.usable() {
                        "tui.dsh_plugin_missing"
                    } else {
                        enabled_label(row.enabled)
                    };
                    parts.push(locale.text(state));
                    if row.read_only_reason.is_some() {
                        parts.push(locale.text("tui.dsh_plugin_read_only"));
                    }
                    if let Some(summary) = row
                        .meta
                        .as_ref()
                        .and_then(|meta| meta.summary(language))
                        .or(row.description.as_deref())
                    {
                        parts.push(summary);
                    }
                    list_row(&parts.join("  ·  "), index == self.selected, width)
                })
                .collect()
        };
        empty_or(rows, locale.text("tui.dsh_plugin_empty"))
    }
}

pub(super) fn entry_details(row: &api::Entry, locale: LocaleContext) -> Vec<String> {
    let language = locale.locale.id();
    let mut detail = vec![
        row.title(language)
            .unwrap_or(locale.text("tui.dsh_plugin_unnamed"))
            .into(),
        entry_state(row, locale).into(),
    ];
    if let Some(summary) = row.meta.as_ref().and_then(|meta| meta.summary(language)) {
        detail.push(summary.into());
    }
    if !row.writable() {
        detail.push(locale.text("tui.dsh_plugin_read_only").into());
    }
    detail.extend([row.module_name.clone(), row.entry_id.clone()]);
    detail
}

fn entry_state(row: &api::Entry, locale: LocaleContext) -> &'static str {
    locale.text(match row.fiber_phase.as_deref() {
        Some("active") => "tui.dsh_plugin_active",
        Some("pending" | "loading" | "unloading") => "tui.workbench_loading",
        Some("failed") => "tui.dsh_plugin_failed",
        _ => enabled_label(row.enabled),
    })
}

fn enabled_label(enabled: bool) -> &'static str {
    if enabled {
        "tui.dsh_plugin_enabled"
    } else {
        "tui.dsh_plugin_disabled"
    }
}

pub(super) fn install_values(review: &api::Reviewed, locale: LocaleContext) -> Vec<String> {
    let mut values = vec![review.spec.clone()];
    match (&review.name, &review.version) {
        (Some(name), Some(version)) => values.push(format!("{name} @ {version}")),
        _ => values.push(locale.text("tui.dsh_plugin_unresolved_identity").into()),
    }
    let location = match review.kind.as_str() {
        "registry" => "tui.dsh_plugin_registry",
        "path" => "tui.dsh_plugin_path",
        "git" => "tui.dsh_plugin_git",
        "tarball" => "tui.dsh_plugin_tarball",
        _ => "tui.dsh_plugin_source",
    };
    let as_label = locale.text(location);
    values.push(
        review
            .via
            .as_ref()
            .map_or_else(|| as_label.into(), |via| format!("{as_label} · {via}")),
    );
    values.extend(review.description.clone());
    values
}

pub(super) fn receipt(
    change: &api::Change,
    restore: Option<&api::Change>,
    locale: LocaleContext,
) -> Vec<String> {
    let result = locale.text(application(&change.application));
    let persisted = locale.text(if change.changed {
        "tui.dsh_plugin_profile_changed"
    } else {
        "tui.dsh_plugin_profile_same"
    });
    let mut rows = vec![format!("{result} · {persisted}")];
    if let Some(error) = &change.error {
        let label = match error.code.as_str() {
            "management-required" | "unaddressable" | "not-removable" => "tui.dsh_plugin_read_only",
            "incompatible-version" | "unsupported-platform" => "tui.dsh_plugin_incompatible",
            "unexpected-package" | "stale-approval" => "tui.dsh_plugin_refresh_needed",
            _ => "tui.dsh_plugin_refused",
        };
        rows.push(locale.text(label).into());
    }
    if !change.pending_builds.is_empty() {
        rows.push(format!(
            "{} · {}",
            locale.text("tui.dsh_plugin_builds_pending"),
            change.pending_builds.join(", ")
        ));
    }
    if let Some(restored) = restore {
        rows.push(format!(
            "{} · {}",
            locale.text("tui.dsh_plugin_restore"),
            locale.text(application(&restored.application))
        ));
    }
    rows
}

fn application(value: &api::Application) -> &'static str {
    match value {
        api::Application::Applied => "tui.dsh_plugin_applied",
        api::Application::RestartRequired => "tui.dsh_plugin_restart",
        api::Application::Overridden => "tui.dsh_plugin_overridden",
        api::Application::Failed => "tui.dsh_plugin_failed",
        api::Application::Cancelled => "tui.dsh_plugin_cancelled",
        api::Application::Unknown => "tui.dsh_plugin_unknown",
    }
}

fn list_row(text: &str, selected: bool, width: usize) -> Line<'static> {
    let width = width.saturating_sub(2);
    let text: String = text
        .chars()
        .map(|ch| if ch.is_control() { ' ' } else { ch })
        .collect();
    let body = fit_display_width(&truncate_display_width(&text, width), width);
    let (prefix, style) = if selected {
        ("› ", theme::style(theme::Role::Selected))
    } else {
        ("  ", Style::default())
    };
    Line::styled(format!("{prefix}{body}"), style)
}

fn wrapped(text: &[String], width: usize) -> Vec<Line<'static>> {
    text.iter()
        .flat_map(|value| value.lines())
        .flat_map(|line| {
            let safe: String = line
                .chars()
                .map(|ch| if ch.is_control() { ' ' } else { ch })
                .collect();
            wrap_dialog_line(Line::raw(safe), width)
        })
        .collect()
}

fn empty_or(rows: Vec<Line<'static>>, text: &'static str) -> Vec<Line<'static>> {
    if rows.is_empty() {
        vec![Line::raw(text)]
    } else {
        rows
    }
}
