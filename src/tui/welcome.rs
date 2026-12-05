use super::{App, Block, Frame, Line, LocaleContext, Paragraph, Rect, Span, Style};
use super::{
    glyphs,
    keymap::Action,
    logo,
    shortcuts_bar::{action_hints, hints, shortcuts_line},
    theme, wrap_text,
};
use ratatui::style::Modifier;

enum WelcomeModel {
    Configure,
    Ready,
    Choose,
    Waiting(&'static str),
}

impl App {
    fn welcome_model(&self) -> WelcomeModel {
        if let Some(dsh) = &self.dsh {
            return if !dsh.connected {
                WelcomeModel::Waiting("tui.dsh_reconnecting")
            } else if dsh.has_selected_model() {
                WelcomeModel::Ready
            } else {
                WelcomeModel::Choose
            };
        }
        if self.dsh_connect.is_some() {
            return WelcomeModel::Waiting("tui.dsh_connecting");
        }
        if self.native_online() == Some(false) {
            return WelcomeModel::Waiting("tui.host_offline");
        }
        if self.loading.is_some() {
            return WelcomeModel::Waiting("tui.loading_conversation");
        }
        if self.model_ready()
            && (self.native.is_some() || !self.config.needs_preset_credentials(&self.credentials))
        {
            WelcomeModel::Ready
        } else {
            WelcomeModel::Configure
        }
    }

    pub(super) fn draw_welcome(&self, frame: &mut Frame, area: Rect) {
        if area.is_empty() {
            return;
        }
        let note_width = area.width.saturating_sub(2).max(1);
        let notes = self.welcome_notes(self.welcome_model(), note_width);
        let note_height = (notes.len() as u16).min(area.height);
        let note_area = Rect::new(
            area.x + (area.width - note_width) / 2,
            area.bottom() - note_height,
            note_width,
            note_height,
        );
        let logo_height = area
            .height
            .saturating_sub(note_height.saturating_add(u16::from(note_height > 0)));
        self.draw_welcome_logo(frame, Rect::new(area.x, area.y, area.width, logo_height));
        if !note_area.is_empty() {
            frame.render_widget(Paragraph::new(notes).centered(), note_area);
        }
    }

    fn draw_welcome_logo(&self, frame: &mut Frame, area: Rect) {
        if area.is_empty() {
            return;
        }
        let palette = theme::current();
        if area.width < logo::WIDTH || area.height < logo::HEIGHT {
            let wordmark = Line::styled("CLAT", theme::style(theme::Role::Logo)).centered();
            frame.render_widget(wordmark, centered(area, area.width, 1));
            return;
        }
        let panel_width = area.width.saturating_sub(4).min(72);
        let panel_height = logo::HEIGHT + 4;
        if panel_width >= logo::WIDTH + 8 && area.height >= panel_height {
            let panel = centered(area, panel_width, panel_height);
            let stroke = theme::blend(palette.bg_base, palette.prompt_border, 0.85);
            frame.render_widget(
                Block::bordered()
                    .border_type(glyphs::border_type())
                    .border_style(Style::default().fg(stroke)),
                panel,
            );
        }
        frame.render_widget(
            Paragraph::new(logo::animated(self.welcome_time())),
            centered(area, logo::WIDTH, logo::HEIGHT),
        );
    }

    fn welcome_notes(&self, state: WelcomeModel, width: u16) -> Vec<Line<'static>> {
        let locale = self.locale;
        let action = |key, label| welcome_action(locale, key, label);
        match state {
            WelcomeModel::Configure => {
                let mut rows = vec![action("/model", "tui.welcome_configure_model")];
                rows.extend(
                    wrap_text(
                        locale.text("tui.welcome_configure_detail"),
                        usize::from(width),
                    )
                    .into_iter()
                    .map(|row| Line::styled(row, theme::current().muted())),
                );
                rows
            }
            WelcomeModel::Ready => {
                let mut items = hints(&[
                    ("/resume", "tui.welcome_shortcut_resume"),
                    ("/model", "tui.welcome_shortcut_model"),
                ]);
                items.extend(action_hints(&self.bindings, Action::Help).take(1));
                let (line, _) = shortcuts_line(
                    &items,
                    None,
                    false,
                    |key| locale.text(key).to_owned(),
                    usize::from(width),
                );
                if line.spans.is_empty() {
                    Vec::new()
                } else {
                    vec![line]
                }
            }
            WelcomeModel::Choose => vec![action("/model", "tui.welcome_choose_model")],
            WelcomeModel::Waiting(status) => {
                vec![Line::styled(locale.text(status), theme::current().muted())]
            }
        }
    }
}

fn welcome_action(locale: LocaleContext, key: &str, label: &'static str) -> Line<'static> {
    Line::from(vec![
        Span::styled(
            format!("{key:<9}"),
            Style::default()
                .fg(theme::current().accent_user)
                .add_modifier(Modifier::BOLD),
        ),
        Span::raw(locale.text(label)),
    ])
}

fn centered(area: Rect, width: u16, height: u16) -> Rect {
    let width = width.min(area.width);
    let height = height.min(area.height);
    Rect::new(
        area.x + (area.width - width) / 2,
        area.y + (area.height - height) / 2,
        width,
        height,
    )
}
