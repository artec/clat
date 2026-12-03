use super::*;
use theme::{ThemeMode, ThemePreference};

#[derive(Clone, Copy)]
pub(super) struct ThemePicker {
    original: ThemeMode,
    selected: usize,
}

impl App {
    pub(super) fn open_theme_picker(&mut self) {
        self.theme_picker = Some(ThemePicker {
            original: theme::current_mode(),
            selected: match self.appearance.preference {
                ThemePreference::Auto => 0,
                ThemePreference::Fixed(k) => 1 + k as usize,
            },
        });
    }
    pub(super) fn preview_mode(&mut self, mode: ThemeMode) {
        theme::set_mode(mode);
        self.conversation.invalidate_theme_cache();
        theme::appearance::emit_cursor();
    }
    pub(super) fn theme_key(&mut self, key: KeyEvent) -> bool {
        let Some(mut picker) = self.theme_picker else {
            return false;
        };
        match key.code {
            KeyCode::Esc => {
                self.preview_mode(picker.original);
                self.theme_picker = None;
            }
            KeyCode::Up | KeyCode::Down => {
                picker.selected =
                    (picker.selected + if key.code == KeyCode::Up { 6 } else { 1 }) % 7;
                self.theme_picker = Some(picker);
                let pref = entry(picker.selected);
                if let ThemePreference::Fixed(k) = pref
                    && !k.supported()
                {
                    return true;
                }
                self.preview_mode(self.appearance.resolve(pref));
            }
            KeyCode::Enter => self.apply_theme_preference(entry(picker.selected)),
            _ => {}
        }
        true
    }
    pub(super) fn apply_theme_preference(&mut self, pref: ThemePreference) {
        let id = match pref {
            ThemePreference::Fixed(k) if !k.supported() => {
                self.flash_message(
                    UiMessage::new("tui.theme_requires_truecolor")
                        .arg("name", self.locale.text(k.label_key())),
                );
                return;
            }
            ThemePreference::Fixed(k) => k.id(),
            ThemePreference::Auto => "auto",
        };
        if let Err(detail) = self.appearance.save(serde_json::json!({"tuiTheme":id})) {
            self.flash_message(UiMessage::new("common.error").arg("detail", detail));
            return;
        }
        self.appearance.preference = pref;
        self.preview_mode(self.appearance.resolve(pref));
        self.theme_picker = None;
        self.appearance.watch(self.event_sender.clone());
        self.flash_message(
            UiMessage::new("tui.theme_saved").arg("name", self.locale.text(label(pref))),
        );
    }
    pub(super) fn toggle_compact(&mut self) {
        let enabled = !self.appearance.compact;
        match self
            .appearance
            .save(serde_json::json!({"tuiCompact":enabled}))
        {
            Ok(()) => {
                self.appearance.compact = enabled;
                self.conversation.invalidate_theme_cache();
                self.flash_message(UiMessage::new(if enabled {
                    "tui.compact_enabled"
                } else {
                    "tui.compact_disabled"
                }));
            }
            Err(detail) => self.flash_message(UiMessage::new("common.error").arg("detail", detail)),
        }
    }
    pub(super) fn draw_theme_picker(&self, frame: &mut Frame, area: Rect) {
        let Some(picker) = self.theme_picker else {
            return;
        };
        let rect = centered_rect(84, 11.min(popup_height_cap(area)), area);
        let room = rect.height.saturating_sub(3).max(1) as usize;
        let start = (picker.selected + 1).saturating_sub(room);
        let mut rows = Vec::new();
        for i in (start..7).take(room) {
            let pref = entry(i);
            let name = self.locale.text(label(pref));
            let kind = self.appearance.resolve(pref);
            let p = theme::Palette::new(
                if let ThemePreference::Fixed(k) = pref {
                    k
                } else {
                    kind
                },
                theme::level(),
            );
            let description = if i == 0 {
                self.locale.text(kind.label_key())
            } else {
                self.locale.text(DESCRIPTIONS[i - 1])
            };
            let mut spans = vec![
                Span::raw(if i == picker.selected {
                    glyphs::selection_bar()
                } else {
                    " "
                }),
                Span::raw(if self.appearance.preference == pref {
                    " ✓ "
                } else {
                    "   "
                }),
                Span::raw(name),
                Span::raw("  "),
                Span::styled(description, theme::style(theme::Role::Dim)),
            ];
            if rect.width >= 54 {
                spans.push(Span::raw("  "));
                spans.extend(
                    [
                        p.bg_light,
                        p.accent_brand,
                        p.accent_thinking,
                        p.accent_success,
                        p.accent_warning,
                    ]
                    .map(|c| Span::styled("■ ", Style::default().fg(c))),
                );
            }
            let line = Line::from(spans);
            rows.push(if i == picker.selected {
                line.style(theme::current().selection())
            } else {
                line
            });
        }
        rows.push(Line::from(self.locale.text("tui.theme_picker_footer")).centered());
        self.layout.modal(rect);
        frame.render_widget(Clear, rect);
        frame.render_widget(
            Paragraph::new(rows).block(popup_block(self.locale.text("tui.theme_picker_title"))),
            rect,
        );
    }
}
fn entry(index: usize) -> ThemePreference {
    index.checked_sub(1).map_or(ThemePreference::Auto, |i| {
        ThemePreference::Fixed(ThemeMode::ALL[i])
    })
}
fn label(pref: ThemePreference) -> &'static str {
    match pref {
        ThemePreference::Auto => "tui.theme_auto",
        ThemePreference::Fixed(k) => k.label_key(),
    }
}
const DESCRIPTIONS: [&str; 6] = [
    "tui.theme_clat_night_desc",
    "tui.theme_clat_day_desc",
    "tui.theme_tokyo_night_desc",
    "tui.theme_rose_pine_desc",
    "tui.theme_oscura_desc",
    "tui.theme_terminal_desc",
];
