use super::*;
use std::sync::Arc;

enum Action {
    Followup {
        block: u64,
        index: usize,
    },
    ViewUserBlock(u64),
    OpenLink {
        anchor: Rect,
        url: Arc<str>,
    },
    CopyTable {
        format: super::markdown::TableCopyFormat,
        data: Arc<super::markdown::TableData>,
    },
}

impl PartialEq for Action {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Followup { block: a, index: i }, Self::Followup { block: b, index: j }) => {
                a == b && i == j
            }
            (Self::ViewUserBlock(a), Self::ViewUserBlock(b)) => a == b,
            (Self::OpenLink { anchor: a, url: u1 }, Self::OpenLink { anchor: b, url: u2 }) => {
                a == b && u1 == u2
            }
            (
                Self::CopyTable {
                    format: f1,
                    data: d1,
                },
                Self::CopyTable {
                    format: f2,
                    data: d2,
                },
            ) => f1 == f2 && Arc::ptr_eq(d1, d2),
            _ => false,
        }
    }
}

impl Eq for Action {}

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
        if let Some((_, format, data)) = self
            .layout
            .table_actions
            .iter()
            .find(|(rect, _, _)| rect.contains(point.into()))
        {
            return Some(Action::CopyTable {
                format: *format,
                data: data.clone(),
            });
        }
        self.layout
            .links
            .iter()
            .find(|(rect, _)| rect.contains(point.into()))
            .map(|(rect, url)| Action::OpenLink {
                anchor: *rect,
                url: url.clone(),
            })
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
                        Action::OpenLink { anchor, url } => self.open_link_popover(anchor, url),
                        Action::CopyTable { format, data } => self.copy_table_data(format, &data),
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

    pub(super) fn open_transcript_url(&mut self, url: &str) {
        if !crate::host::open_link(url) {
            self.flash_message(UiMessage::new("web.open_url_failed"));
        }
    }

    fn copy_table_data(
        &mut self,
        format: super::markdown::TableCopyFormat,
        data: &super::markdown::TableData,
    ) {
        let payload = data.format(format);
        if self.copy_text_to_clipboard(&payload) {
            self.flash_message(
                UiMessage::new("tui.table_copied_format").arg("format", format.format_name()),
            );
        } else {
            self.flash_message(UiMessage::new("tui.copy_failed"));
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
        for (rect, _, _) in self
            .layout
            .table_actions
            .iter()
            .filter(|(rect, _, _)| rect.contains(point.into()))
        {
            for x in rect.x..rect.right() {
                let cell = &mut frame.buffer_mut()[(x, rect.y)];
                cell.fg = theme::current().text_primary;
                if !theme::current().is_bandless() {
                    cell.set_bg(theme::current().bg_hover);
                }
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
            matches!(app.release_content_click(point, KeyModifiers::NONE), Some(Action::OpenLink { url: target, .. }) if target.as_ref() == url)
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

    #[test]
    fn table_copy_action_bar_exposes_clickable_buttons_and_formats_payload() {
        let mut harness = Harness::trusted("table-copy-hit", 90, 24);
        harness.app.conversation.push_assistant_for_test(
            "| step | pct |\n| --- | :---: |\n| link | 65% |\n| table | 100% |",
        );
        harness.draw_projection();
        assert_eq!(
            harness.app.layout.table_actions.len(),
            4,
            "four table copy buttons should be hit-testable"
        );
        let (tsv_rect, fmt, data) = harness.app.layout.table_actions[0].clone();
        assert_eq!(fmt, super::super::markdown::TableCopyFormat::Tsv);
        assert_eq!(data.to_tsv(), "step\tpct\nlink\t65%\ntable\t100%");

        let point = (tsv_rect.x, tsv_rect.y);
        let mouse = |kind| MouseEvent {
            kind,
            column: point.0,
            row: point.1,
            modifiers: KeyModifiers::NONE,
        };
        harness
            .app
            .route_content_click(&mouse(MouseEventKind::Down(MouseButton::Left)));
        assert!(matches!(
            harness.app.release_content_click(point, KeyModifiers::NONE),
            Some(Action::CopyTable {
                format: super::super::markdown::TableCopyFormat::Tsv,
                ..
            })
        ));
    }
}
