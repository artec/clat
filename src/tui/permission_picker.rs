//! `/perm` 弹框（权限三档的冷切换入口，2026-08-19）。`/permission` 是
//! 同义别名。
//!
//! 三行模式选择器（仿 /model /resume 的弹窗惯例）：↑↓ 移动、Enter 选
//! 择、Esc 取消；当前档行有标记。**Full Access 有确认子态**（P4）——
//! 冷切换没有待批的调用上下文，误触直达"不再有任何弹窗"，需要第二
//! 次明确按 Enter；权限弹框内的热升级（w/f 键）有完整调用上下文在
//! 眼前，单键直切（有意的不对称，对 DSH RiskConfirmation 的裁剪）。
//! DSH 的 Auto 自动审查沿用二次确认。已处于目标档位时不重复确认。

use crate::permission::PermissionMode;
use crate::tui::theme;
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::text::Line;
use ratatui::widgets::Paragraph;

/// 三档的说明文案（弹框行 + /help 共用）。
pub(crate) fn dsh_mode_description(
    mode: PermissionMode,
    locale: clat_core::client_ports::presentation::LocaleContext,
) -> &'static str {
    match mode {
        PermissionMode::ReadOnly => "",
        PermissionMode::ProjectWrite => locale.text("tui.dsh_write_description"),
        PermissionMode::FullAccess => locale.text("tui.dsh_full_description"),
    }
}

pub(crate) const MODES: [PermissionMode; 3] = [
    PermissionMode::ReadOnly,
    PermissionMode::ProjectWrite,
    PermissionMode::FullAccess,
];
const DSH_FULL_ACCESS: &str = "danger-full-access";
const DSH_AUTO_REVIEW: &str = "auto";

/// 词汇源：local（CLAT 文案）或 dsh（DSH preset 词汇 + prompt 通道
/// Apply——/permission 命令经宿主落定，非 set_permission_mode）。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum PermissionSource {
    Local,
    Dsh,
}

#[derive(Clone, Copy)]
enum Confirmation {
    FullAccess,
    AutoReview,
}

pub(crate) struct PermissionPicker {
    pub(crate) locale: clat_core::client_ports::presentation::LocaleContext,
    selected: usize,
    confirmation: Option<Confirmation>,
    scroll: usize,
    scroll_max: usize,
    source: PermissionSource,
    dsh: Option<DshPresets>,
}

struct DshPresets {
    request: u64,
    current: Option<String>,
    options: Vec<crate::dsh::commands::PermissionChoice>,
    error: Option<String>,
    loading: bool,
}

pub(crate) enum PermissionPickerAction {
    Continue,
    Cancel,
    Apply(PermissionMode),
    ApplyDsh(String),
}

impl PermissionPicker {
    pub(super) fn shortcut_hints(&self) -> Vec<super::shortcuts_bar::Hint> {
        use super::shortcuts_bar::hints;
        if let Some(confirmation) = self.confirmation {
            let label = match confirmation {
                Confirmation::FullAccess => "tui.shortcuts_confirm_full_access",
                Confirmation::AutoReview => "tui.shortcuts_confirm_dsh_auto",
            };
            hints(&[("Enter", label), ("Esc", "tui.shortcuts_back")])
        } else {
            hints(&[
                ("Enter", "tui.shortcuts_select"),
                ("↑/↓", "tui.shortcuts_select"),
                ("Esc", "tui.shortcuts_close"),
            ])
        }
    }

    pub(crate) fn new(current: PermissionMode) -> Self {
        Self {
            locale: clat_core::client_ports::presentation::LocaleContext::default(),
            selected: MODES
                .iter()
                .position(|mode| *mode == current)
                .unwrap_or_default(),
            confirmation: None,
            scroll: 0,
            scroll_max: 0,
            source: PermissionSource::Local,
            dsh: None,
        }
    }

    /// dsh 形态构造（键位与 FA 确认子态同 local，仅词汇与 Apply 通道
    /// 不同——INV-U9）。
    pub(crate) fn new_dsh(current: PermissionMode) -> Self {
        Self {
            locale: clat_core::client_ports::presentation::LocaleContext::default(),
            selected: MODES
                .iter()
                .position(|mode| *mode == current)
                .unwrap_or_default(),
            confirmation: None,
            scroll: 0,
            scroll_max: 0,
            source: PermissionSource::Dsh,
            dsh: None,
        }
    }

    pub(super) fn dsh_loading(request: u64) -> Self {
        let mut picker = Self::new_dsh(PermissionMode::default());
        picker.dsh = Some(DshPresets {
            request,
            current: None,
            options: Vec::new(),
            error: None,
            loading: true,
        });
        picker
    }

    pub(super) fn dsh_loaded(
        &mut self,
        request: u64,
        current: Option<&str>,
        result: Result<crate::dsh::commands::PermissionCatalog, crate::dsh::client::DshApiError>,
    ) {
        let Some(dsh) = self.dsh.as_mut().filter(|dsh| dsh.request == request) else {
            return;
        };
        dsh.current = current.map(str::to_owned);
        dsh.loading = false;
        match result {
            Ok(catalog) => {
                dsh.options = catalog.options;
                self.selected = dsh
                    .options
                    .iter()
                    .position(|option| Some(option.value.as_str()) == current)
                    .unwrap_or(0);
            }
            Err(error) => dsh.error = Some(error.to_string()),
        }
    }

    pub(super) fn dsh_current(&mut self, current: Option<&str>) {
        if let Some(dsh) = &mut self.dsh {
            dsh.current = current.map(str::to_owned);
        }
    }

    fn dsh_lines(&self, width: usize) -> Vec<Line<'static>> {
        let dsh = self.dsh.as_ref().expect("a native DSH picker");
        if dsh.loading {
            return vec![Line::from(
                self.locale
                    .text("tui.dsh_permission_catalog_loading")
                    .to_owned(),
            )];
        }
        if let Some(error) = &dsh.error {
            return super::popup::wrap_text(error, width)
                .into_iter()
                .map(Line::from)
                .collect();
        }
        if dsh.options.is_empty() {
            return vec![Line::from(
                self.locale
                    .text("tui.dsh_permission_catalog_empty")
                    .to_owned(),
            )];
        }
        dsh.options
            .iter()
            .enumerate()
            .map(|(index, option)| {
                let description = option.description.as_deref().unwrap_or("");
                let row = format!("{}  {description}", option.name);
                let row = crate::tui::picker_row(
                    &row,
                    dsh.current.as_deref() == Some(&option.value),
                    width,
                );
                super::popup::selectable_row(
                    row.strip_prefix(' ').unwrap_or(&row),
                    "",
                    index == self.selected,
                )
            })
            .collect()
    }

    fn label(&self, mode: PermissionMode) -> String {
        match self.source {
            // local 的 Display 词汇即产品标签（Read Only / Project Write /
            // Full Access）。
            PermissionSource::Local => self
                .locale
                .text(match mode {
                    PermissionMode::ReadOnly => "web.read_only",
                    PermissionMode::ProjectWrite => "web.project_write",
                    PermissionMode::FullAccess => "web.full_access",
                })
                .into(),
            PermissionSource::Dsh => self
                .locale
                .text(match mode {
                    PermissionMode::ReadOnly => "web.read_only",
                    PermissionMode::ProjectWrite => "tui.workspace_write",
                    PermissionMode::FullAccess => "web.full_access",
                })
                .into(),
        }
    }

    fn description(&self, mode: PermissionMode) -> &'static str {
        match self.source {
            PermissionSource::Local => self.locale.text(match mode {
                PermissionMode::ReadOnly => "tui.every_side_effect_asks_before_it_runs",
                PermissionMode::ProjectWrite => {
                    "tui.file_edits_reads_and_network_tools_run_commands_and_destructive_tools_ask"
                }
                PermissionMode::FullAccess => "tui.no_approval_prompts_at_all",
            }),
            PermissionSource::Dsh => dsh_mode_description(mode, self.locale),
        }
    }

    pub(crate) fn handle_key(
        &mut self,
        key: ratatui::crossterm::event::KeyEvent,
        current: PermissionMode,
    ) -> PermissionPickerAction {
        use ratatui::crossterm::event::KeyCode;
        use ratatui::crossterm::event::KeyModifiers;
        // 提交/取消只认裸键（对抗审计 2026-08-19）：CLAT 开着
        // keyboard-enhancement，Shift/Ctrl/Alt+Enter 以独立事件到达——
        // 主输入里它们是换行肌肉记忆，在选择器里却会套用选择（甚至
        // 进入 FA 确认）。方向键不受限。
        let plain_enter = key.code == KeyCode::Enter && key.modifiers == KeyModifiers::NONE;
        let plain_esc = key.code == KeyCode::Esc && key.modifiers == KeyModifiers::NONE;
        if let Some(confirmation) = self.confirmation {
            if plain_enter {
                self.confirmation = None;
                return match confirmation {
                    Confirmation::AutoReview => {
                        PermissionPickerAction::ApplyDsh(DSH_AUTO_REVIEW.into())
                    }
                    Confirmation::FullAccess if self.dsh.is_some() => {
                        PermissionPickerAction::ApplyDsh(DSH_FULL_ACCESS.into())
                    }
                    Confirmation::FullAccess => {
                        PermissionPickerAction::Apply(PermissionMode::FullAccess)
                    }
                };
            }
            // Esc 只退出确认，回列表（用户可能想改选别的档）。
            if plain_esc {
                self.confirmation = None;
                self.scroll = 0;
                return PermissionPickerAction::Continue;
            }
            self.scroll = match key.code {
                KeyCode::Up | KeyCode::PageUp => self.scroll.saturating_sub(1),
                KeyCode::Down | KeyCode::PageDown => {
                    self.scroll.saturating_add(1).min(self.scroll_max)
                }
                KeyCode::Home => 0,
                KeyCode::End => self.scroll_max,
                _ => self.scroll,
            };
            return PermissionPickerAction::Continue;
        }
        match key.code {
            KeyCode::Up => {
                self.selected = self.selected.saturating_sub(1);
                PermissionPickerAction::Continue
            }
            KeyCode::Down => {
                let count = self
                    .dsh
                    .as_ref()
                    .map_or(MODES.len(), |dsh| dsh.options.len());
                self.selected = (self.selected + 1).min(count.saturating_sub(1));
                PermissionPickerAction::Continue
            }
            KeyCode::Esc if plain_esc => PermissionPickerAction::Cancel,
            KeyCode::Enter if plain_enter => {
                if self.dsh.is_some() {
                    return self.select_dsh_preset();
                }
                let mode = MODES[self.selected];
                // 从非 FA 切到 FA 需要二次确认（P4）；已在 FA 则无变化。
                if mode == PermissionMode::FullAccess && current != PermissionMode::FullAccess {
                    self.confirmation = Some(Confirmation::FullAccess);
                    PermissionPickerAction::Continue
                } else {
                    PermissionPickerAction::Apply(mode)
                }
            }
            _ => PermissionPickerAction::Continue,
        }
    }

    fn select_dsh_preset(&mut self) -> PermissionPickerAction {
        let Some(dsh) = &self.dsh else {
            return PermissionPickerAction::Continue;
        };
        let Some(option) = dsh.options.get(self.selected) else {
            return PermissionPickerAction::Continue;
        };
        let confirmation = match option.value.as_str() {
            DSH_FULL_ACCESS => Some(Confirmation::FullAccess),
            DSH_AUTO_REVIEW => Some(Confirmation::AutoReview),
            _ => None,
        };
        if confirmation.is_some() && dsh.current.as_deref() != Some(&option.value) {
            self.confirmation = confirmation;
            self.scroll = 0;
            PermissionPickerAction::Continue
        } else {
            PermissionPickerAction::ApplyDsh(option.value.clone())
        }
    }

    fn mode_line(
        &self,
        mode: PermissionMode,
        current: PermissionMode,
        width: usize,
        label_width: usize,
        selected: bool,
    ) -> Line<'static> {
        let row = format!(
            "{:<width$}{}",
            self.label(mode),
            self.description(mode),
            width = label_width,
        );
        let row = crate::tui::picker_row(&row, mode == current, width);
        if selected {
            crate::tui::popup::selectable_row(row.strip_prefix(' ').unwrap_or(&row), "", true)
        } else {
            Line::from(row)
        }
    }
    pub(crate) fn draw(&mut self, frame: &mut Frame, area: Rect, current: PermissionMode) -> Rect {
        use super::popup::{
            DialogSize, paint_dialog, selected_window_start, shortcut_footer, wrap_text,
        };
        let size = DialogSize::Small;
        let width = size.inner_width(area).max(1);
        let confirming = self.confirmation.is_some();
        let mut lines = if let Some(confirmation) = self.confirmation {
            let (title, warning) = match confirmation {
                Confirmation::FullAccess => ("tui.enable_full", "tui.full_warning"),
                Confirmation::AutoReview => ("tui.dsh_enable_auto", "tui.dsh_auto_warning"),
            };
            let mut lines = vec![Line::styled(
                self.locale.text(title),
                theme::style(theme::Role::Bold),
            )];
            for key in [warning, "tui.full_advice"] {
                lines.extend(
                    wrap_text(self.locale.text(key), width)
                        .into_iter()
                        .map(Line::from),
                );
            }
            lines
        } else if self.dsh.is_some() {
            self.dsh_lines(width)
        } else {
            let label_width = if self.source == PermissionSource::Local {
                14
            } else {
                16
            };
            MODES
                .iter()
                .enumerate()
                .map(|(index, mode)| {
                    self.mode_line(*mode, current, width, label_width, index == self.selected)
                })
                .collect()
        };
        let key = match self.confirmation {
            Some(Confirmation::FullAccess) => "tui.full_confirm",
            Some(Confirmation::AutoReview) => "tui.dsh_auto_confirm",
            None => "tui.mode_footer",
        };
        let footer = super::render::wrap_keeping_phrases(self.locale.text(key), width);
        let layout = size.layout(area, 0, lines.len(), footer.len());
        let visible = usize::from(layout.body.height);
        self.scroll_max = lines.len().saturating_sub(visible.max(1));
        self.scroll = self.scroll.min(self.scroll_max);
        let offset = if confirming {
            self.scroll
        } else {
            selected_window_start(self.selected, lines.len(), visible)
        };
        let page: Vec<_> = lines.drain(offset..).take(visible).collect();
        paint_dialog(frame, layout.outer, "/perm", confirming);
        frame.render_widget(Paragraph::new(page), layout.body);
        let footer: Vec<_> = footer.iter().map(|row| shortcut_footer(row)).collect();
        frame.render_widget(Paragraph::new(footer), layout.footer);
        layout.outer
    }
}

/// 不变量 P4：冷切换进入 Full Access 必须经过确认子态——未确认的
/// Enter 不产生 Apply。pre-fix（无确认门）上第一个 Enter 断言失败。
#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::crossterm::event::KeyCode;

    fn key(code: KeyCode) -> ratatui::crossterm::event::KeyEvent {
        ratatui::crossterm::event::KeyEvent::from(code)
    }

    #[test]
    fn full_access_requires_a_confirm_step() {
        let mut picker = PermissionPicker::new(PermissionMode::ProjectWrite);
        // 选中 FA 行（列表第三行）。
        picker.handle_key(key(KeyCode::Down), PermissionMode::ProjectWrite);
        picker.handle_key(key(KeyCode::Down), PermissionMode::ProjectWrite);
        // 第一次 Enter：进入确认子态，不 Apply。
        assert!(matches!(
            picker.handle_key(key(KeyCode::Enter), PermissionMode::ProjectWrite),
            PermissionPickerAction::Continue
        ));
        // 再次 Enter：生效。
        assert!(matches!(
            picker.handle_key(key(KeyCode::Enter), PermissionMode::ProjectWrite),
            PermissionPickerAction::Apply(PermissionMode::FullAccess)
        ));

        // Esc 在确认子态里只退回列表，随后可改选别档。
        let mut picker = PermissionPicker::new(PermissionMode::ProjectWrite);
        picker.handle_key(key(KeyCode::Down), PermissionMode::ProjectWrite);
        picker.handle_key(key(KeyCode::Down), PermissionMode::ProjectWrite);
        picker.handle_key(key(KeyCode::Enter), PermissionMode::ProjectWrite);
        assert!(matches!(
            picker.handle_key(key(KeyCode::Esc), PermissionMode::ProjectWrite),
            PermissionPickerAction::Continue
        ));
        assert!(matches!(
            picker.handle_key(key(KeyCode::Up), PermissionMode::ProjectWrite),
            PermissionPickerAction::Continue
        ));
        assert!(matches!(
            picker.handle_key(key(KeyCode::Enter), PermissionMode::ProjectWrite),
            PermissionPickerAction::Apply(PermissionMode::ProjectWrite)
        ));
    }

    /// 非 FA 档位（与已处于 FA 的 FA）单键直选——确认门只属于升权。
    #[test]
    fn other_modes_apply_directly() {
        let mut picker = PermissionPicker::new(PermissionMode::FullAccess);
        assert!(matches!(
            picker.handle_key(key(KeyCode::Enter), PermissionMode::FullAccess),
            PermissionPickerAction::Apply(PermissionMode::FullAccess)
        ));
        let mut picker = PermissionPicker::new(PermissionMode::FullAccess);
        picker.handle_key(key(KeyCode::Up), PermissionMode::FullAccess);
        picker.handle_key(key(KeyCode::Up), PermissionMode::FullAccess);
        assert!(matches!(
            picker.handle_key(key(KeyCode::Enter), PermissionMode::FullAccess),
            PermissionPickerAction::Apply(PermissionMode::ReadOnly)
        ));
    }
}
