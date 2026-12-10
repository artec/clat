//! Local settings UI. Edits are staged in this dialog until explicitly confirmed.
use super::*;
use clat_core::client_ports::presentation::{
    ProcessView, SharedUiEdit, SharedUiSettings, load_preference,
};
use serde_json::{Value, json};
use theme::{ThemeMode, ThemePreference};

mod panel;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Setting {
    Updates,
    Time,
    Clock,
    Process,
    Language,
    Theme,
    AutoDark,
    AutoLight,
    Compact,
    Sticky,
    Timeline,
    SidePane,
    Wheel,
    Motion,
    Bell,
    SuggestionStatus,
    Shortcuts,
}

impl Setting {
    const ALL: [Self; 17] = [
        Self::Language,
        Self::Updates,
        Self::Time,
        Self::Clock,
        Self::Process,
        Self::Theme,
        Self::AutoDark,
        Self::AutoLight,
        Self::Compact,
        Self::Sticky,
        Self::Timeline,
        Self::SidePane,
        Self::Wheel,
        Self::Motion,
        Self::Bell,
        Self::SuggestionStatus,
        Self::Shortcuts,
    ];

    fn keys(self) -> (&'static str, &'static str, &'static str) {
        match self {
            Self::Updates => ("updates", "general", "autoCheck update upgrade"),
            Self::Time => ("time", "reading", "time timestamp"),
            Self::Clock => ("clock", "reading", "clock hour 12 24 time format"),
            Self::Process => ("process", "reading", "processView summary fold collapse"),
            Self::Language => ("language", "general", "language locale i18n"),
            Self::Theme => ("theme", "appearance", "theme color"),
            Self::AutoDark => ("auto_dark", "appearance", "auto dark night"),
            Self::AutoLight => ("auto_light", "appearance", "auto light day"),
            Self::Compact => ("compact", "appearance", "compact layout density"),
            Self::Sticky => ("sticky", "reading", "sticky header question"),
            Self::Timeline => ("timeline", "reading", "navigation scrollbar timeline"),
            Self::SidePane => (
                "side_pane",
                "appearance",
                "sidebar workbench dock wide layout",
            ),
            Self::Wheel => ("wheel", "input", "mouse wheel scroll lines"),
            Self::Motion => ("motion", "appearance", "animation reduced motion"),
            Self::Bell => ("bell", "input", "bell sound notification completion"),
            Self::SuggestionStatus => {
                ("suggestions", "input", "suggestions autocomplete companion")
            }
            Self::Shortcuts => ("shortcuts", "input", "keymap keybindings keyboard F1"),
        }
    }

    fn label(self, locale: LocaleContext) -> &'static str {
        locale.text(&format!("tui.settings_{}", self.keys().0))
    }

    fn group(self, locale: LocaleContext) -> &'static str {
        locale.text(&format!("tui.settings_group_{}", self.keys().1))
    }

    fn scope(self) -> &'static str {
        match self {
            Self::Updates | Self::Time | Self::Process => "tui.settings_scope_shared",
            Self::SuggestionStatus => "tui.settings_scope_companion",
            _ => "tui.settings_scope_terminal",
        }
    }

    fn terminal_key(self) -> Option<&'static str> {
        Some(match self {
            Self::Language => "language",
            Self::Theme => "tuiTheme",
            Self::AutoDark => "tuiAutoDarkTheme",
            Self::AutoLight => "tuiAutoLightTheme",
            Self::Compact => "tuiCompact",
            Self::Sticky => "tuiStickyHeader",
            Self::Timeline => "tuiShowTimeline",
            Self::SidePane => "tuiSidePane",
            Self::Wheel => "tuiWheelRows",
            Self::Motion => "tuiReduceMotion",
            Self::Bell => "tuiCompletionBell",
            Self::Clock => "tuiClock",
            _ => return None,
        })
    }

    fn picks_palette(self) -> bool {
        matches!(self, Self::Theme | Self::AutoDark | Self::AutoLight)
    }

    fn default_value(self) -> Value {
        match self {
            Self::Updates | Self::Time | Self::Sticky | Self::Timeline | Self::Bell => json!(true),
            Self::SidePane => json!(true),
            Self::Motion | Self::Compact => json!(false),
            Self::Theme => json!("auto"),
            Self::AutoDark => json!(ThemeMode::Dark.id()),
            Self::AutoLight => json!(ThemeMode::Light.id()),
            Self::Wheel => json!(WHEEL_SCROLL_ROWS),
            Self::Process => json!(ProcessView::Summaries),
            Self::Language => json!("system"),
            Self::Clock => json!("24"),
            Self::Shortcuts | Self::SuggestionStatus => Value::Null,
        }
    }

    fn choices(self) -> Vec<Value> {
        match self {
            Self::Clock => vec![json!("24"), json!("12")],
            Self::Process => vec![json!(ProcessView::Summaries), json!(ProcessView::Expanded)],
            Self::Wheel => (1..=12).map(|rows| json!(rows)).collect(),
            Self::Language => ["system", "en", "zh-Hans", "zh-Hant"]
                .into_iter()
                .map(|id| json!(id))
                .collect(),
            Self::Theme | Self::AutoDark | Self::AutoLight => {
                let auto = (self == Self::Theme).then(|| json!("auto"));
                auto.into_iter()
                    .chain(
                        ThemeMode::ALL
                            .into_iter()
                            .filter(|mode| mode.supported())
                            .map(|mode| json!(mode.id())),
                    )
                    .collect()
            }
            _ => vec![json!(true), json!(false)],
        }
    }

    fn value_label(self, value: &Value, locale: LocaleContext) -> String {
        if let Some(on) = value.as_bool() {
            return locale
                .text(if on {
                    "tui.settings_on"
                } else {
                    "tui.settings_off"
                })
                .into();
        }
        let id = value.as_str().unwrap_or_default();
        match self {
            Self::Theme | Self::AutoDark | Self::AutoLight => {
                match theme::parse_theme_preference(id) {
                    Some(ThemePreference::Fixed(mode)) => locale.text(mode.label_key()).into(),
                    _ => locale.text("tui.theme_auto").into(),
                }
            }
            Self::Language => match id {
                "en" => "English",
                "zh-Hans" => "简体中文",
                "zh-Hant" => "繁體中文",
                _ => locale.text("common.system"),
            }
            .into(),
            Self::Process => locale
                .text(if id == "expanded" {
                    "web.all_steps"
                } else {
                    "web.work_summaries"
                })
                .into(),
            Self::Shortcuts => locale.text("tui.settings_open").into(),
            Self::SuggestionStatus => locale.text("tui.settings_unavailable").into(),
            Self::Clock => locale
                .text(if id == "12" {
                    "tui.settings_clock_12"
                } else {
                    "tui.settings_clock_24"
                })
                .into(),
            _ => value.to_string(),
        }
    }
}

pub(super) struct SettingsDialog {
    selected: usize,
    query: String,
    searching: bool,
    edit: Option<Edit>,
    error: Option<String>,
    language: LanguagePreference,
    suggestions: Option<bool>,
    hits: Vec<(Rect, usize)>,
}

struct Edit {
    setting: Setting,
    values: Vec<Value>,
    selected: usize,
    reset: bool,
}

impl SettingsDialog {
    fn matching(&self, locale: LocaleContext) -> Vec<Setting> {
        let q = self.query.to_lowercase();
        let groups = ["general", "reading", "appearance", "input"];
        groups
            .into_iter()
            .flat_map(|group| {
                Setting::ALL
                    .into_iter()
                    .filter(move |setting| setting.keys().1 == group)
            })
            .filter(|setting| {
                let text = format!(
                    "{} {} {}",
                    setting.label(locale),
                    setting.group(locale),
                    setting.keys().2
                );
                q.split_whitespace()
                    .all(|word| text.to_lowercase().contains(word))
            })
            .collect()
    }
}

impl App {
    pub(super) fn settings_editing(&self) -> Option<bool> {
        self.settings.as_ref()?.edit.as_ref().map(|edit| edit.reset)
    }

    pub(super) fn settings_palette_preview(&self) -> bool {
        self.settings
            .as_ref()
            .and_then(|dialog| dialog.edit.as_ref())
            .is_some_and(|edit| edit.setting.picks_palette() && !edit.reset)
    }

    pub(super) fn refresh_shared_settings(&mut self) {
        if let Some(path) = crate::upgrade::discovery::desktop_preferences_path()
            && let Ok(saved) = SharedUiSettings::load(&path)
        {
            self.shared_settings = saved;
        }
    }

    pub(super) fn sync_transcript_preferences(&mut self) {
        let target = (
            self.shared_settings.show_message_time,
            self.shared_settings.process_view == Some(ProcessView::Expanded),
        );
        let compact = super::layout_v2::effective_compact(
            self.appearance.compact,
            super::layout_v2::frame_rows(),
        );
        let hour12 = self.appearance.hour12;
        let reading_changed = self.conversation.reading_preferences() != target;
        let clock_changed = self.conversation.hour12() != hour12;
        if !reading_changed && !clock_changed && self.conversation.is_compact() == compact {
            return;
        }
        let anchor = (self.conversation_scroll_from_bottom > 0)
            .then(|| {
                self.conversation
                    .row_anchor(self.conversation_start, self.card_visibility)
            })
            .flatten();
        self.conversation.set_compact(compact);
        if reading_changed {
            self.conversation.set_reading_preferences(target);
        }
        if clock_changed {
            self.conversation.set_hour12(hour12);
        }
        let width = conversation_wrap_width(self.conversation_area);
        self.conversation.ensure_rendered(width);
        if let Some((id, _)) = anchor {
            self.conversation.preserve_round_for_identity(id);
            self.conversation.ensure_rendered(width);
        }
        let total = self.conversation.total_lines(self.card_visibility);
        if let Some(start) = anchor.and_then(|anchor| {
            self.conversation
                .row_for_anchor(anchor, self.card_visibility)
        }) {
            self.conversation_scroll_from_bottom = total
                .saturating_sub(self.conversation_visible_rows())
                .saturating_sub(start);
        }
        self.conversation_rows = total;
    }

    pub(super) fn open_settings(&mut self) {
        self.refresh_shared_settings();
        let language = self
            .appearance
            .path
            .as_ref()
            .and_then(|path| load_preference(path).ok())
            .unwrap_or_default();
        let suggestions = if let Some(native) = &self.native {
            Some(native.suggestions_enabled)
        } else {
            self.application.as_ref().and_then(|app| {
                app.utility_settings_view()
                    .ok()
                    .map(|settings| settings.suggestions_enabled)
            })
        };
        self.settings = Some(SettingsDialog {
            selected: 0,
            query: String::new(),
            searching: false,
            edit: None,
            error: None,
            language,
            suggestions,
            hits: Vec::new(),
        });
    }

    fn setting_value(&self, key: Setting, dialog: &SettingsDialog) -> Value {
        match key {
            Setting::Updates => json!(self.shared_settings.auto_check),
            Setting::Time => json!(self.shared_settings.show_message_time),
            Setting::Clock => json!(if self.appearance.hour12 { "12" } else { "24" }),
            Setting::Process => json!(self.shared_settings.process_view.unwrap_or_default()),
            Setting::Language => json!(dialog.language.id()),
            Setting::Theme => match self.appearance.preference {
                ThemePreference::Auto => json!("auto"),
                ThemePreference::Fixed(mode) => json!(mode.id()),
            },
            Setting::AutoDark => json!(self.appearance.dark.id()),
            Setting::AutoLight => json!(self.appearance.light.id()),
            Setting::Compact => json!(self.appearance.compact),
            Setting::Sticky => json!(self.appearance.sticky),
            Setting::Timeline => json!(self.appearance.timeline),
            Setting::SidePane => json!(self.appearance.side_pane),
            Setting::Wheel => json!(self.appearance.wheel_rows),
            Setting::Motion => json!(self.appearance.reduce_motion),
            Setting::Bell => json!(self.appearance.completion_bell),
            Setting::SuggestionStatus => json!(dialog.suggestions),
            Setting::Shortcuts => Value::Null,
        }
    }

    fn save_setting(
        &mut self,
        key: Setting,
        value: &Value,
        dialog: &mut SettingsDialog,
    ) -> Result<(), String> {
        if let Some(name) = key.terminal_key() {
            self.appearance.save(json!({name: value}))?;
            let mut appearance = theme::appearance::Appearance::read(self.appearance.path.clone());
            if !matches!(key, Setting::Theme) {
                appearance.preference = self.appearance.preference;
            }
            self.appearance = appearance;
            self.appearance.watch(self.event_sender.clone());
            self.preview_mode(self.appearance.resolve(self.appearance.preference));
            if key == Setting::Language {
                dialog.language = value
                    .as_str()
                    .and_then(LanguagePreference::parse)
                    .unwrap_or_default();
                self.apply_language_context(LocaleContext::system(dialog.language));
            }
        } else {
            let path = crate::upgrade::discovery::desktop_preferences_path()
                .ok_or("preferences path unavailable")?;
            let edit = serde_json::from_value::<SharedUiEdit>(json!({"key": match key {
                    Setting::Updates => "autoCheck",
                    Setting::Time => "showMessageTime",
                    Setting::Process => "processView",
                    _ => return Ok(()),
                }, "value":value}))
            .map_err(|error| error.to_string())?;
            self.shared_settings = SharedUiSettings::save(&path, edit)?;
        }
        Ok(())
    }

    fn begin_settings_edit(&self, key: Setting, dialog: &mut SettingsDialog, reset: bool) {
        let values = if reset {
            vec![key.default_value()]
        } else {
            key.choices()
        };
        let current = self.setting_value(key, dialog);
        let selected = values
            .iter()
            .position(|value| value == &current)
            .unwrap_or(0);
        dialog.edit = Some(Edit {
            setting: key,
            values,
            selected,
            reset,
        });
        dialog.error = None;
    }

    fn edit_settings_key(&mut self, key: KeyEvent, dialog: &mut SettingsDialog) {
        let Some(mut edit) = dialog.edit.take() else {
            return;
        };
        match key.code {
            KeyCode::Esc => {
                if edit.setting.picks_palette() {
                    self.preview_mode(self.appearance.resolve(self.appearance.preference));
                }
                dialog.error = None;
                return;
            }
            KeyCode::Enter => {
                match self.save_setting(edit.setting, &edit.values[edit.selected], dialog) {
                    Ok(()) => {
                        dialog.error = None;
                        return;
                    }
                    Err(error) => {
                        dialog.error = Some(error);
                        if edit.setting.picks_palette() {
                            self.preview_mode(self.appearance.resolve(self.appearance.preference));
                        }
                    }
                }
            }
            KeyCode::Up | KeyCode::Down if !edit.reset => {
                let len = edit.values.len();
                edit.selected =
                    (edit.selected + if key.code == KeyCode::Up { len - 1 } else { 1 }) % len;
                if edit.setting.picks_palette()
                    && let Some(pref) = edit.values[edit.selected]
                        .as_str()
                        .and_then(theme::parse_theme_preference)
                {
                    self.preview_mode(self.appearance.resolve(pref));
                }
            }
            _ => {}
        }
        dialog.edit = Some(edit);
    }

    pub(super) fn handle_settings_key(&mut self, key: KeyEvent) -> bool {
        let Some(mut dialog) = self.settings.take() else {
            return false;
        };
        let hits = dialog.matching(self.locale);
        if dialog.edit.is_some() {
            self.edit_settings_key(key, &mut dialog);
        } else if !(dialog.searching && edit_query(&mut dialog, key)) {
            match key.code {
                KeyCode::Esc => return true,
                KeyCode::Char('/') => dialog.searching = true,
                KeyCode::Up => dialog.selected = dialog.selected.saturating_sub(1),
                KeyCode::Down => {
                    dialog.selected = (dialog.selected + 1).min(hits.len().saturating_sub(1))
                }
                KeyCode::Home => dialog.selected = 0,
                KeyCode::End => dialog.selected = hits.len().saturating_sub(1),
                KeyCode::Enter | KeyCode::Char(' ' | 'd')
                    if let Some(&setting) = hits.get(dialog.selected) =>
                {
                    match (
                        key.code,
                        setting,
                        self.setting_value(setting, &dialog).as_bool(),
                    ) {
                        (KeyCode::Enter, Setting::Shortcuts, _) => {
                            self.settings = Some(dialog);
                            self.open_shortcuts_help();
                            return true;
                        }
                        (_, Setting::SuggestionStatus, _) => {}
                        (KeyCode::Char(' '), _, Some(value)) => {
                            dialog.error = self
                                .save_setting(setting, &json!(!value), &mut dialog)
                                .err();
                        }
                        (KeyCode::Enter | KeyCode::Char('d'), setting, _)
                            if setting != Setting::Shortcuts =>
                        {
                            self.begin_settings_edit(
                                setting,
                                &mut dialog,
                                key.code == KeyCode::Char('d'),
                            );
                        }
                        _ => {}
                    }
                }
                _ => {}
            }
        }
        self.settings = Some(dialog);
        true
    }

    pub(super) fn paste_settings(&mut self, text: &str) {
        if let Some(dialog) = &mut self.settings
            && dialog.searching
        {
            let available = 256usize.saturating_sub(dialog.query.chars().count());
            dialog
                .query
                .extend(text.chars().filter(|ch| !ch.is_control()).take(available));
            dialog.selected = 0;
        }
    }
}

fn edit_query(dialog: &mut SettingsDialog, key: KeyEvent) -> bool {
    match key.code {
        KeyCode::Esc | KeyCode::Enter => dialog.searching = false,
        KeyCode::Backspace => {
            dialog.query.pop();
            dialog.selected = 0;
        }
        KeyCode::Char(ch)
            if !key
                .modifiers
                .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
                && dialog.query.len() < 256 =>
        {
            dialog.query.push(ch);
            dialog.selected = 0;
        }
        _ => return false,
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tui::snapshot_tests::Harness;
    use clat_core::client_ports::presentation::load_ui_preferences;

    #[test]
    fn side_pane_preference_persists_and_reflows_open_workbench() {
        let mut terminal = Harness::trusted("settings-side-pane", 140, 28);
        let profile = terminal.storage_root.join("ui/terminal.json");
        terminal.app.appearance = theme::appearance::Appearance::read(Some(profile.clone()));
        terminal.draw_projection();
        terminal.key(KeyCode::F(6));
        assert!(terminal.app.workbench_docked());
        terminal.app.open_settings();
        terminal.key(KeyCode::Char('/'));
        terminal.app.paste_settings("side pane");
        terminal.key(KeyCode::Enter);
        terminal.key(KeyCode::Char(' '));
        terminal.key(KeyCode::Esc);
        terminal.draw_projection();
        assert_eq!(load_ui_preferences(&profile).unwrap()["tuiSidePane"], false);
        assert!(terminal.app.workbench_is_modal());
        assert!(terminal.app.workbench_has_key_focus());
    }

    #[test]
    fn settings_panel_question_takes_focus_and_returns_to_same_row() {
        let mut terminal = Harness::trusted("settings-question", 80, 24);
        terminal.app.bell = BellMode::Off;
        terminal.app.open_settings();
        terminal.key(KeyCode::Down);
        let selection = terminal.app.settings.as_ref().unwrap().selected;
        let (answer_tx, answer_rx) = mpsc::channel();
        terminal.event(UiEvent::Worker(WorkerMessage::AskUserRequest {
            question: crate::AskQuestion {
                presentation: None,
                question: "Choose how to continue".into(),
                options: vec![crate::AskOption {
                    label: "Continue".into(),
                    description: None,
                }],
                allow_custom: false,
            },
            answer_tx,
        }));
        assert!(matches!(
            terminal.app.modal_shortcut_surface(),
            Some(shortcuts_bar::Surface::Question)
        ));
        terminal.key(KeyCode::Enter);
        assert!(answer_rx.try_recv().is_ok());
        assert!(terminal.app.pending_ask_user.is_none());
        assert_eq!(terminal.app.settings.as_ref().unwrap().selected, selection);
        assert!(matches!(
            terminal.app.modal_shortcut_surface(),
            Some(shortcuts_bar::Surface::Settings)
        ));
    }

    #[test]
    fn settings_panel_reset_preview_and_active_row_fit_small_and_large_terminals() {
        for (width, height) in [(60, 16), (80, 24), (120, 32)] {
            let mut terminal = Harness::trusted("settings-geometry", width, height);
            terminal.app.locale = LocaleContext::default();
            terminal.app.open_settings();
            terminal.key(KeyCode::End);
            terminal.draw_projection();
            let dialog = terminal.app.settings.as_ref().unwrap();
            assert!(
                dialog
                    .hits
                    .iter()
                    .any(|(_, index)| *index == dialog.selected)
            );

            terminal.key(KeyCode::Char('/'));
            terminal.app.paste_settings("wheel");
            terminal.key(KeyCode::Enter);
            terminal.app.appearance.wheel_rows = 7;
            terminal.key(KeyCode::Char('d'));
            let screen = terminal.draw_projection();
            for key in ["tui.settings_scope_terminal", "tui.settings_edit_keys"] {
                assert!(
                    screen.contains(LocaleContext::default().text(key)),
                    "{screen}"
                );
            }
            assert!(
                screen.contains(
                    &LocaleContext::default().render(
                        &UiMessage::new("tui.settings_reset_confirm")
                            .arg("current", 7)
                            .arg("default", 2)
                    )
                ),
                "{screen}"
            );
        }
    }

    #[test]
    fn settings_panel_reset_has_no_effect_until_confirmed_and_can_retry() {
        let mut terminal = Harness::trusted("settings-reset", 60, 16);
        let profile = terminal.storage_root.join("ui/terminal.json");
        std::fs::create_dir_all(profile.parent().unwrap()).unwrap();
        std::fs::write(&profile, r#"{"tuiWheelRows":7,"tuiCompletionBell":false}"#).unwrap();
        terminal.app.appearance = theme::appearance::Appearance::read(Some(profile.clone()));
        assert!(terminal.app.handle_local_presentation_command("/settings"));
        terminal.key(KeyCode::Char('/'));
        terminal.app.paste_settings("wheel");
        terminal.key(KeyCode::Enter);
        terminal.key(KeyCode::Char('d'));
        assert!(
            terminal
                .app
                .settings
                .as_ref()
                .unwrap()
                .edit
                .as_ref()
                .unwrap()
                .reset
        );
        assert_eq!(terminal.app.appearance.wheel_rows, 7);
        terminal.key(KeyCode::Esc);
        assert_eq!(load_ui_preferences(&profile).unwrap()["tuiWheelRows"], 7);

        terminal.key(KeyCode::Char('d'));
        std::fs::write(&profile, "invalid json").unwrap();
        terminal.key(KeyCode::Enter);
        assert!(terminal.app.settings.as_ref().unwrap().error.is_some());
        assert_eq!(terminal.app.appearance.wheel_rows, 7);
        std::fs::write(&profile, r#"{"tuiWheelRows":7,"tuiCompletionBell":false}"#).unwrap();
        terminal.key(KeyCode::Enter);
        assert!(terminal.app.settings.as_ref().unwrap().edit.is_none());
        assert_eq!(terminal.app.appearance.wheel_rows, WHEEL_SCROLL_ROWS);
        let saved = load_ui_preferences(&profile).unwrap();
        assert_eq!(saved["tuiWheelRows"], WHEEL_SCROLL_ROWS);
        assert_eq!(saved["tuiCompletionBell"], false);
    }

    #[test]
    fn clock_format_switches_todays_question_time_between_24_and_12_hour() {
        use clat_core::client_ports::presentation::Locale;

        let mut terminal = Harness::trusted("settings-clock", 100, 24);
        let profile = terminal.storage_root.join("ui/terminal.json");
        std::fs::create_dir_all(profile.parent().unwrap()).unwrap();
        std::fs::write(&profile, r#"{"tuiClock":"nope"}"#).unwrap();
        terminal.app.appearance = theme::appearance::Appearance::read(Some(profile.clone()));
        assert!(
            !terminal.app.appearance.hour12,
            "unknown clock stays 24-hour"
        );
        terminal.app.locale = LocaleContext::new(Locale::English);
        terminal.app.shared_settings.show_message_time = true;
        terminal.app.conversation.push_user("when".into());
        let before = terminal.draw_projection();
        assert!(
            !before.contains(" AM") && !before.contains(" PM"),
            "default clock is 24-hour: {before}"
        );

        terminal.app.open_settings();
        terminal.key(KeyCode::Char('/'));
        terminal.app.paste_settings("hour");
        terminal.key(KeyCode::Enter);
        terminal.key(KeyCode::Enter);
        terminal.key(KeyCode::Down);
        terminal.key(KeyCode::Enter);
        terminal.key(KeyCode::Esc);
        terminal.app.shared_settings.show_message_time = true;
        let after = terminal.draw_projection();
        assert_eq!(load_ui_preferences(&profile).unwrap()["tuiClock"], "12");
        assert!(terminal.app.appearance.hour12);
        assert!(terminal.app.conversation.hour12());
        assert!(
            after.contains(" AM") || after.contains(" PM"),
            "12-hour clock marks morning or afternoon: {after}"
        );
    }

    #[test]
    fn settings_list_accepts_held_arrow_repeats_but_ignores_toggle_repeats() {
        let mut terminal = Harness::trusted("settings-repeat", 60, 16);
        assert!(terminal.app.handle_local_presentation_command("/settings"));
        let start = terminal.app.settings.as_ref().unwrap().selected;

        let repeat = |code: KeyCode| {
            let mut key = KeyEvent::from(code);
            key.kind = KeyEventKind::Repeat;
            UiEvent::Terminal(Event::Key(key))
        };
        terminal.event(repeat(KeyCode::Down));
        terminal.event(repeat(KeyCode::Down));
        let after_down = terminal.app.settings.as_ref().unwrap().selected;
        assert_eq!(after_down, start + 2, "held Down repeats must advance list");

        terminal.event(repeat(KeyCode::Up));
        assert_eq!(
            terminal.app.settings.as_ref().unwrap().selected,
            start + 1,
            "held Up repeat must move back up"
        );

        // 长按 Space/Enter/Esc 不得误切开关、进入编辑或关闭面板。
        let before_edit = terminal.app.settings.as_ref().unwrap().edit.is_some();
        terminal.event(repeat(KeyCode::Char(' ')));
        terminal.event(repeat(KeyCode::Enter));
        terminal.event(repeat(KeyCode::Esc));
        assert!(terminal.app.settings.is_some(), "held Esc must not close");
        assert_eq!(
            terminal.app.settings.as_ref().unwrap().edit.is_some(),
            before_edit,
            "held Enter must not trigger edit"
        );
    }
}
