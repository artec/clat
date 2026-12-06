use super::*;
use std::sync::Arc;

#[derive(PartialEq, Eq)]
enum Action {
    Followup { block: u64, index: usize },
    ViewUserBlock(u64),
    OpenWeb(Arc<str>),
}

pub(super) struct Press {
    point: (u16, u16),
    action: Action,
}

impl App {
    fn content_action(&self, point: (u16, u16)) -> Option<Action> {
        if let Some(&(_, block)) = self
            .layout
            .folded_users
            .iter()
            .find(|(rect, _)| rect.contains(point.into()))
        {
            return Some(Action::ViewUserBlock(block));
        }
        if let Some(&(_, block, index)) = self
            .layout
            .followups
            .iter()
            .find(|(rect, _, _)| rect.contains(point.into()))
        {
            return Some(Action::Followup { block, index });
        }
        self.layout
            .links
            .iter()
            .find(|(rect, _)| rect.contains(point.into()))
            .map(|(_, url)| Action::OpenWeb(url.clone()))
    }

    pub(super) fn route_content_click(&mut self, mouse: &MouseEvent) -> bool {
        let point = (mouse.column, mouse.row);
        match mouse.kind {
            MouseEventKind::Down(MouseButton::Left) => {
                self.layout.pressed_content = mouse
                    .modifiers
                    .is_empty()
                    .then(|| self.content_action(point))
                    .flatten()
                    .map(|action| Press { point, action });
            }
            MouseEventKind::Up(MouseButton::Left) => {
                if let Some(action) = self.release_content_click(point, mouse.modifiers) {
                    self.selection = None;
                    match action {
                        Action::Followup { block, index } => self.click_followup(block, index),
                        Action::ViewUserBlock(block) => {
                            self.layout.block_focus = Some(block);
                            self.open_focused_block();
                        }
                        Action::OpenWeb(url) => self.open_transcript_url(&url),
                    }
                    return true;
                }
            }
            MouseEventKind::Drag(_)
            | MouseEventKind::ScrollUp
            | MouseEventKind::ScrollDown
            | MouseEventKind::ScrollLeft
            | MouseEventKind::ScrollRight => {
                self.layout.pressed_content = None;
            }
            _ => {}
        }
        false
    }

    fn release_content_click(
        &mut self,
        point: (u16, u16),
        modifiers: KeyModifiers,
    ) -> Option<Action> {
        let press = self.layout.pressed_content.take()?;
        (press.point == point
            && modifiers.is_empty()
            && self.content_action(point).as_ref() == Some(&press.action))
        .then_some(press.action)
    }

    fn open_transcript_url(&mut self, url: &str) {
        if !crate::host::open_link(url) {
            self.flash_message(UiMessage::new("web.open_url_failed"));
        }
    }

    pub(super) fn paint_content_hover(&self, frame: &mut Frame) {
        let Some(point) = self.layout.pointer else {
            return;
        };
        if let Some(rect) = self
            .layout
            .followups
            .iter()
            .map(|(rect, _, _)| rect)
            .chain(self.layout.folded_users.iter().map(|(rect, _)| rect))
            .find(|rect| rect.contains(point.into()))
        {
            for x in rect.x..rect.right() {
                frame.buffer_mut()[(x, rect.y)].set_bg(theme::current().bg_hover);
            }
        }
        for (rect, _) in self
            .layout
            .links
            .iter()
            .filter(|(rect, _)| rect.contains(point.into()))
        {
            for x in rect.x..rect.right() {
                let cell = &mut frame.buffer_mut()[(x, rect.y)];
                cell.modifier.insert(Modifier::UNDERLINED);
                cell.fg = theme::current().text_primary;
            }
        }
    }

    pub(super) fn paint_link_preview(&self, frame: &mut Frame) {
        let Some(point) = self.layout.pointer else {
            return;
        };
        let Some((_, url)) = self
            .layout
            .links
            .iter()
            .find(|(rect, _)| rect.contains(point.into()))
        else {
            return;
        };
        let gap = self.layout.header_gap.get();
        let prefix = "| ";
        let prefix_w = unicode_width::UnicodeWidthStr::width(prefix);
        let room = usize::from(gap.width);
        if room <= prefix_w.saturating_add(8) {
            return;
        }
        let text = popup::truncate_display_width(url, room - prefix_w);
        let url_w = unicode_width::UnicodeWidthStr::width(text.as_str()) as u16;
        frame.render_widget(
            Span::styled(prefix, theme::style(theme::Role::Dim)),
            Rect::new(gap.x, gap.y, prefix_w as u16, 1),
        );
        frame.render_widget(
            Span::styled(text, Style::default().fg(theme::current().accent_user)),
            Rect::new(gap.x.saturating_add(prefix_w as u16), gap.y, url_w, 1),
        );
    }
}

#[cfg(all(test, feature = "runtime-tests"))]
mod tests {
    use super::*;
    use crate::tui::snapshot_tests::Harness;

    #[test]
    fn url_mouse_click_uses_the_rendered_target_and_drag_cancels_it() {
        let mut harness = Harness::trusted("url-hit", 52, 24);
        let url = "https://example.com/a/(v2)?name=value";
        harness
            .app
            .conversation
            .push_user(format!("看这个 （{url}）。"));
        harness
            .app
            .conversation
            .push_assistant_for_test("[相同标题](https://another.test)");
        harness.draw_projection();
        let (rect, _) = harness
            .app
            .layout
            .links
            .iter()
            .find(|(_, target)| target.as_ref() == url)
            .expect("visible user URL");
        let point = (rect.x, rect.y);
        let mouse = |kind| MouseEvent {
            kind,
            column: point.0,
            row: point.1,
            modifiers: KeyModifiers::NONE,
        };
        let app = &mut harness.app;
        app.route_content_click(&mouse(MouseEventKind::Down(MouseButton::Left)));
        assert!(
            matches!(app.release_content_click(point, KeyModifiers::NONE), Some(Action::OpenWeb(target)) if target.as_ref() == url)
        );
        app.route_content_click(&mouse(MouseEventKind::Down(MouseButton::Left)));
        app.route_content_click(&mouse(MouseEventKind::Drag(MouseButton::Left)));
        assert!(
            app.release_content_click(point, KeyModifiers::NONE)
                .is_none()
        );
    }

    #[test]
    fn hovering_a_file_link_solidifies_it_and_shows_the_address() {
        let mut harness = Harness::trusted("file-link", 220, 24);
        let root = harness.app.project.root().to_path_buf();
        std::fs::create_dir_all(root.join("docs")).unwrap();
        std::fs::write(root.join("docs/notes.md"), b"x").unwrap();
        harness
            .app
            .conversation
            .push_assistant_for_test("见 [docs/notes.md](docs/notes.md)");
        harness.draw_projection();
        let (rect, target) = harness
            .app
            .layout
            .links
            .iter()
            .find(|(_, target)| target.starts_with("file://") && target.ends_with("/docs/notes.md"))
            .expect("file link")
            .clone();
        let buffer = harness.terminal.backend().buffer().clone();
        let resting = &buffer[(rect.x, rect.y)];
        assert!(!resting.modifier.contains(Modifier::UNDERLINED));
        assert_eq!(resting.fg, theme::current().accent_user);
        harness.event(UiEvent::Terminal(Event::Mouse(MouseEvent {
            kind: MouseEventKind::Moved,
            column: rect.x,
            row: rect.y,
            modifiers: KeyModifiers::NONE,
        })));
        harness.draw_projection();
        let buffer = harness.terminal.backend().buffer().clone();
        let hovered = &buffer[(rect.x, rect.y)];
        assert!(hovered.modifier.contains(Modifier::UNDERLINED));
        assert_eq!(hovered.fg, theme::current().text_primary);
        let gap = harness.app.layout.header_gap.get();
        assert_eq!(buffer[(gap.x, gap.y)].symbol(), "|");
        assert_eq!(buffer[(gap.x + 1, gap.y)].symbol(), " ");
        let header = (0..buffer.area.width)
            .map(|x| buffer[(x, gap.y)].symbol())
            .collect::<String>();
        let bar = header.find('|').expect(&header);
        let file = header.find("file:").expect(&header);
        let logo = header.find("CLAT").expect(&header);
        assert!(bar < file && file < logo, "{header}");
        assert!(target.ends_with("/docs/notes.md"));
    }
}
