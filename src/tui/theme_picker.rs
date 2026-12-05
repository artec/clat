use super::*;
use theme::{ThemeMode, ThemePreference};

#[derive(Clone, Copy)]
pub(super) struct ThemePicker {
    original: ThemeMode,
    selected: usize,
}

impl App {
    pub(super) fn open_theme_picker(&mut self) {
        if self.appearance.preference != ThemePreference::Auto
            && let Some(mode) = theme::appearance::system_mode()
        {
            theme::set_detected_mode(mode);
        }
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
                    self.preview_mode(picker.original);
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
    fn add_swatches(
        &self,
        spans: &mut Vec<Span<'static>>,
        rect: Rect,
        pref: ThemePreference,
        p: theme::Palette,
    ) {
        let native = matches!(pref, ThemePreference::Fixed(ThemeMode::Terminal));
        let label = self.locale.text("tui.theme_native_swatch");
        let swatch_width = if native {
            UnicodeWidthStr::width(label)
        } else {
            10
        };
        let used = spans.iter().map(Span::width).sum::<usize>();
        let inner = usize::from(popup_block("").inner(rect).width);
        if used + swatch_width + 2 > inner {
            return;
        }
        spans.push(Span::raw(" ".repeat(inner - used - swatch_width)));
        if native {
            spans.push(Span::raw(label));
        } else {
            spans.extend(
                [
                    p.bg_light,
                    p.accent_brand,
                    p.accent_thinking,
                    p.accent_success,
                    p.accent_warning,
                ]
                .map(|c| Span::styled(glyphs::choose("■ ", "# "), Style::default().fg(c))),
            );
        }
    }
    pub(super) fn draw_theme_picker(&self, frame: &mut Frame, area: Rect) {
        let Some(picker) = self.theme_picker else {
            return;
        };
        let layout = DialogSize::Small.layout(area, 0, 7, 1);
        let rect = layout.outer;
        let room = usize::from(layout.body.height);
        let start = selected_window_start(picker.selected, 7, room);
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
            let unavailable = matches!(pref, ThemePreference::Fixed(k) if !k.supported());
            let restriction = self
                .locale
                .render(&UiMessage::new("tui.theme_requires_truecolor").arg("name", name));
            let description = if unavailable {
                restriction.as_str()
            } else if i == 0 {
                self.locale.text(kind.label_key())
            } else {
                self.locale.text(DESCRIPTIONS[i - 1])
            };
            let mut spans = vec![
                Span::styled(
                    if i == picker.selected {
                        glyphs::selection_bar()
                    } else {
                        " "
                    },
                    Style::default().fg(theme::current().accent_brand),
                ),
                Span::raw(if self.appearance.preference == pref {
                    glyphs::choose(" ✓ ", " √ ")
                } else {
                    "   "
                }),
                Span::raw(name),
                Span::raw("  "),
                Span::styled(description.to_owned(), theme::style(theme::Role::Dim)),
            ];
            self.add_swatches(&mut spans, rect, pref, p);
            let line = Line::from(spans);
            rows.push(if i == picker.selected {
                line.style(theme::current().selection())
            } else {
                line
            });
        }
        popup::hover_selectable(&mut rows, layout.body, &self.layout);
        self.layout.modal(rect);
        paint_dialog(
            frame,
            rect,
            self.locale.text("tui.theme_picker_title"),
            false,
        );
        frame.render_widget(Paragraph::new(rows), layout.body);
        frame.render_widget(
            popup::shortcut_footer(self.locale.text("tui.theme_picker_footer")),
            layout.footer,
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
