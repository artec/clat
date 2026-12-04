//! Background release discovery and idle Ctrl+U upgrade handoff for the TUI.
use super::*;
use clat_core::client_ports::upgrade::discovery;

pub(super) fn start(sender: SyncSender<UiEvent>) -> mpsc::Sender<()> {
    let (stop, stopped) = mpsc::channel();
    thread::spawn(move || {
        let preferences = discovery::desktop_preferences_path();
        let mut delay = discovery::INITIAL_DELAY;
        let mut shown = None;
        while stopped.recv_timeout(delay) == Err(mpsc::RecvTimeoutError::Timeout) {
            delay = discovery::CHECK_INTERVAL;
            let latest = if preferences
                .as_deref()
                .is_none_or(discovery::automatic_checks_enabled)
            {
                let Ok(metadata) = discovery::fetch_release_metadata() else {
                    continue;
                };
                let Ok(version) =
                    discovery::newer_formal_version(&metadata, env!("CARGO_PKG_VERSION"))
                else {
                    continue;
                };
                version.map(str::to_owned)
            } else {
                None
            };
            if latest != shown {
                shown = latest.clone();
                if sender.send(UiEvent::UpdateNotice(latest)).is_err() {
                    break;
                }
            }
        }
    });
    stop
}

impl App {
    /// 空闲且已检测到新版本时，在输入框左上横线追加 Ctrl+U 升级提示；
    /// 未检测到新版本或运行中保持原标题不变。
    pub(super) fn append_upgrade_title_hint(&self, mut title: Line<'static>) -> Line<'static> {
        if self.running || self.update_version.is_none() {
            return title;
        }
        let separator = match title.spans.last() {
            None => " ",
            Some(span) if span.content.ends_with(' ') => "· ",
            Some(_) => " · ",
        };
        title
            .spans
            .push(Span::styled(separator, theme::style(theme::Role::Faint)));
        title.spans.push(Span::styled(
            self.locale.text("tui.upgrade_hint"),
            theme::style(theme::Role::Success),
        ));
        title
    }

    /// 主界面按下 Ctrl+U：输入框非空时一律让渡给输入框删至行首（不中断编辑退出）；
    /// 输入框为空且有新版本时拦截为升级（忙碌态保护现场）；
    /// 输入框为空且无新版本时静默忽略（不插字符）。
    pub(super) fn handle_upgrade_key(&mut self, key: KeyEvent) -> bool {
        if key.modifiers != KeyModifiers::CONTROL
            || !matches!(key.code, KeyCode::Char('u') | KeyCode::Char('U'))
        {
            return false;
        }
        if !self.input.text().is_empty() {
            return false;
        }
        if self.update_version.is_none() {
            return true;
        }
        if self.upgrade_blocked_by_active_work() {
            self.flash_message(UiMessage::new("tui.upgrade_busy"));
            return true;
        }
        self.upgrade_on_exit = true;
        self.should_quit = true;
        true
    }

    pub(super) fn exit_outcome(&self) -> TuiExit {
        if self.upgrade_on_exit {
            TuiExit::Upgrade(self.locale)
        } else {
            TuiExit::Done
        }
    }

    fn upgrade_blocked_by_active_work(&self) -> bool {
        self.running
            || self
                .compact_handle
                .as_ref()
                .is_some_and(|handle| !handle.is_finished())
    }
}

#[cfg(all(test, feature = "runtime-tests"))]
mod tests {
    use super::*;
    use crate::tui::snapshot_tests::Harness;
    use clat_core::client_ports::presentation::Locale;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    fn render_lines(app: &mut App, width: u16, height: u16) -> Vec<String> {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).expect("test terminal");
        terminal.draw(|frame| app.draw(frame)).expect("draw frame");
        let buffer = terminal.backend().buffer();
        (0..height)
            .map(|y| {
                let mut line = String::new();
                let mut x = 0;
                while x < width {
                    let symbol = buffer[(x, y)].symbol();
                    line.push_str(symbol);
                    x += UnicodeWidthStr::width(symbol).max(1) as u16;
                }
                line
            })
            .collect()
    }

    #[test]
    fn ctrl_u_without_update_notice_is_noop_and_does_not_type_into_composer() {
        let mut harness = Harness::trusted("ctrl-u-no-update", 100, 24);
        let before = render_lines(&mut harness.app, 100, 24);
        assert!(
            before.iter().all(|line| !line.contains("Ctrl+U")),
            "composer must not show Ctrl+U hint before an update is discovered"
        );
        harness.key_with_modifiers(KeyCode::Char('u'), KeyModifiers::CONTROL);
        assert!(!harness.app.should_quit);
        assert!(matches!(harness.app.exit_outcome(), TuiExit::Done));
        assert_eq!(harness.app.input.text(), "");
    }

    #[test]
    fn update_notice_adds_ctrl_u_hint_only_to_composer_title_and_keeps_header_unchanged() {
        let mut harness = Harness::trusted("ctrl-u-composer-hint", 100, 24);
        harness.event(UiEvent::UpdateNotice(Some("9.9.9".into())));

        for (locale, header_text, composer_hint) in [
            (Locale::English, "Update available 9.9.9", "Ctrl+U upgrade"),
            (Locale::Simplified, "发现新版 9.9.9", "Ctrl+U 升级"),
            (Locale::Traditional, "發現新版 9.9.9", "Ctrl+U 升級"),
        ] {
            harness.app.locale = LocaleContext::new(locale);
            let lines = render_lines(&mut harness.app, 100, 24);
            let header = lines[..3].join("\n");
            let composer_top = &lines[harness.app.input_area.y as usize];
            assert!(header.contains(header_text), "header keeps release notice");
            assert!(
                !header.contains("Ctrl+U"),
                "header must stay unchanged without Ctrl+U"
            );
            assert!(
                composer_top.contains(composer_hint),
                "composer top border shows localized Ctrl+U hint: {composer_top}"
            );
        }

        // 无 session（无 Ctrl+G 建议提示）时仍显示输入框左上升级提示。
        harness.app.locale = LocaleContext::new(Locale::Simplified);
        harness.app.session_id = None;
        let lines = render_lines(&mut harness.app, 100, 24);
        let composer_top = &lines[harness.app.input_area.y as usize];
        assert!(composer_top.contains("Ctrl+U 升级"), "{composer_top}");
    }

    #[test]
    fn idle_ctrl_u_exits_with_upgrade_and_active_locale_while_ctrl_c_exits_normally() {
        let mut harness = Harness::trusted("ctrl-u-idle-upgrade", 100, 24);
        harness.event(UiEvent::UpdateNotice(Some("9.9.9".into())));
        let zh = LocaleContext::new(Locale::Simplified);
        harness.app.locale = zh;
        harness.key_with_modifiers(KeyCode::Char('u'), KeyModifiers::CONTROL);
        assert!(harness.app.should_quit);
        assert!(matches!(
            harness.app.exit_outcome(),
            TuiExit::Upgrade(active) if active.locale == Locale::Simplified
        ));

        // 即使检测到新版本，普通 Ctrl+C 仍走普通退出而不触发升级。
        let mut normal = Harness::trusted("ctrl-c-normal-with-update", 100, 24);
        normal.event(UiEvent::UpdateNotice(Some("9.9.9".into())));
        normal.key_with_modifiers(KeyCode::Char('c'), KeyModifiers::CONTROL);
        assert!(normal.app.should_quit);
        assert!(matches!(normal.app.exit_outcome(), TuiExit::Done));
    }

    #[test]
    fn ctrl_u_refuses_upgrade_while_running_and_yields_to_modal_dialogs() {
        let mut harness = Harness::trusted("ctrl-u-busy-and-modal", 100, 24);
        harness.event(UiEvent::UpdateNotice(Some("9.9.9".into())));
        harness.app.running = true;
        let lines = render_lines(&mut harness.app, 100, 24);
        let composer_top = &lines[harness.app.input_area.y as usize];
        assert!(
            !composer_top.contains("Ctrl+U"),
            "running composer keeps steering title without upgrade hint"
        );
        harness.key_with_modifiers(KeyCode::Char('u'), KeyModifiers::CONTROL);
        assert!(!harness.app.should_quit);
        assert!(matches!(harness.app.exit_outcome(), TuiExit::Done));
        assert!(
            harness.app.status.contains("Ctrl+U"),
            "status bar explains waiting or cancelling before Ctrl+U upgrade: {}",
            harness.app.status
        );

        // 打开模态弹窗时，弹窗优先消费按键，不触发升级退出。
        harness.app.running = false;
        harness.app.info_dialog = Some(InfoDialog::new(InfoDialogKind::Help));
        harness.key_with_modifiers(KeyCode::Char('u'), KeyModifiers::CONTROL);
        assert!(!harness.app.should_quit);
        assert!(matches!(harness.app.exit_outcome(), TuiExit::Done));
    }

    #[test]
    fn ctrl_u_edits_non_empty_draft_and_upgrades_only_when_composer_is_empty() {
        let mut harness = Harness::trusted("ctrl-u-draft-vs-upgrade", 100, 24);
        harness.event(UiEvent::UpdateNotice(Some("9.9.9".into())));

        // 存在更新提示且输入框有草稿时：Ctrl+U 只删至行首，绝不退出升级。
        harness.app.input.insert_str("keep editing");
        harness.key_with_modifiers(KeyCode::Char('u'), KeyModifiers::CONTROL);
        assert!(
            !harness.app.should_quit,
            "Ctrl+U with a non-empty draft must not quit for upgrade"
        );
        assert!(matches!(harness.app.exit_outcome(), TuiExit::Done));
        assert_eq!(harness.app.input.text(), "");

        // 同一个更新提示下，当输入框为空时再按 Ctrl+U：才进入升级退出流程。
        harness.key_with_modifiers(KeyCode::Char('u'), KeyModifiers::CONTROL);
        assert!(harness.app.should_quit);
        assert!(matches!(harness.app.exit_outcome(), TuiExit::Upgrade(_)));
    }
}
