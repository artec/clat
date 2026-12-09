use clat::client_ports::presentation::{LocaleContext, UiMessage};
use clat::client_ports::upgrade::{UpgradeOutcome, UpgradeProgress, upgrade_with_progress};
use std::io::{self, IsTerminal, Write};
use std::process::ExitCode;

#[path = "upgrade/bar.rs"]
mod bar;

pub(super) fn run_upgrade(check_only: bool, locale: LocaleContext) -> ExitCode {
    let stdout = io::stdout();
    let dumb = std::env::var("TERM")
        .map(|term| term.eq_ignore_ascii_case("dumb"))
        .unwrap_or(false);
    let tty = stdout.is_terminal() && !dumb;
    let theme = clat::tui::upgrade_bar_theme();
    let mut renderer = bar::UpgradeProgressRenderer::new(stdout.lock(), locale, tty, theme, None);
    let outcome = upgrade_with_progress(check_only, |phase| renderer.on_progress(phase));
    renderer.finish_bar();
    match outcome {
        Ok(outcome) => {
            for line in outcome_lines_localized(outcome, locale) {
                renderer.write_line(&line);
            }
            ExitCode::SUCCESS
        }
        Err(error) => {
            drop(renderer);
            write_line(
                &mut io::stderr().lock(),
                &locale
                    .render(&UiMessage::new("cli.upgrade_error").arg("detail", error.to_string())),
            );
            ExitCode::FAILURE
        }
    }
}

fn write_line(output: &mut impl Write, line: &str) {
    // A closed output pipe must not interrupt verification, replacement or cleanup.
    let _ = writeln!(output, "{line}");
    let _ = output.flush();
}

#[cfg(test)]
fn progress_line(phase: UpgradeProgress) -> String {
    progress_line_localized(phase, LocaleContext::default()).unwrap_or_default()
}
#[cfg(test)]
fn outcome_lines(outcome: UpgradeOutcome) -> Vec<String> {
    outcome_lines_localized(outcome, LocaleContext::default())
}
fn progress_line_localized(phase: UpgradeProgress, locale: LocaleContext) -> Option<String> {
    let msg = match phase {
        UpgradeProgress::Checking { current } => {
            UiMessage::new("cli.upgrade_check").arg("current", current)
        }
        UpgradeProgress::Found { tag } => UiMessage::new("cli.upgrade_found").arg("tag", tag),
        UpgradeProgress::Downloading => UiMessage::new("cli.upgrade_download"),
        UpgradeProgress::DownloadProgress { .. } => return None,
        UpgradeProgress::Verifying => UiMessage::new("cli.upgrade_verify"),
        UpgradeProgress::Extracting => UiMessage::new("cli.upgrade_extract"),
        UpgradeProgress::Verified => UiMessage::new("cli.upgrade_verified"),
        UpgradeProgress::Installing => UiMessage::new("cli.upgrade_install"),
        UpgradeProgress::Installed { tag } => {
            UiMessage::new("cli.upgrade_installed").arg("tag", tag)
        }
    };
    Some(locale.render(&msg))
}
fn outcome_lines_localized(outcome: UpgradeOutcome, locale: LocaleContext) -> Vec<String> {
    let msg = match outcome {
        UpgradeOutcome::UpToDate { latest } => UiMessage::new("cli.upgrade_current")
            .arg("version", env!("CARGO_PKG_VERSION"))
            .arg("latest", latest),
        UpgradeOutcome::Available { tag } => {
            UiMessage::new("cli.upgrade_available").arg("tag", tag)
        }
        UpgradeOutcome::Installed { .. } => UiMessage::new("cli.upgrade_restart"),
    };
    vec![locale.render(&msg)]
}

#[cfg(test)]
mod tests {
    use super::*;
    use clat::tui::UpgradeBarTheme;
    use std::time::{Duration, Instant};

    fn brand_theme() -> UpgradeBarTheme {
        UpgradeBarTheme {
            fill_ansi: "\x1b[38;2;91;141;240m".into(),
            track_ansi: "\x1b[38;2;88;88;88m".into(),
            unicode: true,
        }
    }

    fn strip_ansi(input: &str) -> String {
        let mut out = String::new();
        let mut chars = input.chars().peekable();
        while let Some(ch) = chars.next() {
            if ch == '\x1b' && chars.peek() == Some(&'[') {
                chars.next();
                for next in chars.by_ref() {
                    if ('@'..='~').contains(&next) {
                        break;
                    }
                }
                continue;
            }
            out.push(ch);
        }
        out
    }

    #[test]
    fn progress_output_failure_is_observational_and_does_not_panic() {
        struct ClosedPipe;
        impl Write for ClosedPipe {
            fn write(&mut self, _: &[u8]) -> io::Result<usize> {
                Err(io::ErrorKind::BrokenPipe.into())
            }
            fn flush(&mut self) -> io::Result<()> {
                Err(io::ErrorKind::BrokenPipe.into())
            }
        }
        write_line(&mut ClosedPipe, &progress_line(UpgradeProgress::Installing));
        let mut renderer = bar::UpgradeProgressRenderer::new(
            ClosedPipe,
            LocaleContext::default(),
            true,
            brand_theme(),
            Some(80),
        );
        renderer.on_progress(UpgradeProgress::DownloadProgress {
            downloaded: 512,
            total: Some(1024),
        });
        renderer.finish_bar();
    }

    #[test]
    fn upgrade_progress_renders_each_phase_without_terminal_control_codes() {
        let phases = [
            UpgradeProgress::Checking { current: "2.1.0" },
            UpgradeProgress::Found {
                tag: "v2.2.0".into(),
            },
            UpgradeProgress::Downloading,
            UpgradeProgress::Verifying,
            UpgradeProgress::Extracting,
            UpgradeProgress::Verified,
            UpgradeProgress::Installing,
            UpgradeProgress::Installed {
                tag: "v2.2.0".into(),
            },
        ];
        let lines = phases.into_iter().map(progress_line).collect::<Vec<_>>();
        assert!(lines[0].contains("current version 2.1.0"));
        assert_eq!(lines[1], "✓ Found new version v2.2.0.");
        assert_eq!(lines[5], "✓ Verification successful.");
        assert!(lines[7].contains("Upgrade successful!"));
        assert!(
            lines
                .iter()
                .all(|line| !line.contains(['\x1b', '\r', '\n']))
        );
    }

    #[test]
    fn check_and_current_outcomes_never_claim_installation() {
        let available = outcome_lines(UpgradeOutcome::Available {
            tag: "v2.2.0".into(),
        });
        assert_eq!(available, ["Run `clat upgrade` to install v2.2.0."]);
        let current = outcome_lines(UpgradeOutcome::UpToDate {
            latest: "v2.1.0".into(),
        });
        assert!(current[0].starts_with("✓ CLAT"));
        assert!(!current[0].contains("Upgrade successful"));
        let installed = outcome_lines(UpgradeOutcome::Installed {
            tag: "v2.2.0".into(),
        });
        assert!(installed[0].contains("Restart running CLAT"));
    }

    #[test]
    fn tty_download_progress_renders_themed_thin_bar_and_finishes_before_next_phase() {
        let t0 = Instant::now();
        let total = 55 * 1024 * 1024;
        let mut renderer = bar::UpgradeProgressRenderer::new(
            Vec::<u8>::new(),
            LocaleContext::default(),
            true,
            brand_theme(),
            Some(80),
        );
        renderer.on_progress_at(UpgradeProgress::Downloading, t0);
        renderer.on_progress_at(
            UpgradeProgress::DownloadProgress {
                downloaded: 0,
                total: Some(total),
            },
            t0,
        );
        // 约 48.25 MiB 进度（25/60..59/60），验证主题色 ANSI、半格/细线与 ETA 计算。
        let partial = (total * 45) / 60;
        renderer.on_progress_at(
            UpgradeProgress::DownloadProgress {
                downloaded: partial,
                total: Some(total),
            },
            t0 + Duration::from_secs(6),
        );
        renderer.on_progress_at(
            UpgradeProgress::DownloadProgress {
                downloaded: total,
                total: Some(total),
            },
            t0 + Duration::from_secs(8),
        );
        renderer.on_progress_at(UpgradeProgress::Verifying, t0 + Duration::from_secs(8));

        let raw = String::from_utf8(renderer.into_inner()).unwrap();
        // 含 CLAT 主题品牌色与未填充轨道色。
        assert!(raw.contains("\x1b[38;2;91;141;240m"));
        assert!(raw.contains("\x1b[38;2;88;88;88m"));
        let plain = strip_ansi(&raw);
        let lines: Vec<&str> = plain.lines().collect();
        assert_eq!(lines[0], "⟳ Downloading upgrade...");
        // 进度条行结束后自动换行，验证下一阶段从新行开始，不会覆盖进度条。
        assert_eq!(lines[2], "⟳ Verifying signature and checksum...");
        // 拆出进度条行内每次 \r 刷新帧。
        let frames: Vec<&str> = lines[1].split('\r').filter(|s| !s.is_empty()).collect();
        assert_eq!(frames.len(), 3);
        assert!(frames[0].starts_with("  ────────────────────────────── 0 B/55.00 MiB (--)"));
        assert!(frames[1].contains("╸"));
        assert!(frames[1].contains("41.25 MiB/55.00 MiB (2s)"));
        assert_eq!(
            frames[2],
            "  ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━ 55.00 MiB/55.00 MiB (8s)"
        );
    }

    #[test]
    fn resumed_download_eta_measures_only_new_bytes_and_handles_restart() {
        let t0 = Instant::now();
        let mib = 1024 * 1024;
        let total = 55 * mib;
        let mut renderer = bar::UpgradeProgressRenderer::new(
            Vec::<u8>::new(),
            LocaleContext::default(),
            true,
            UpgradeBarTheme {
                fill_ansi: String::new(),
                track_ansi: String::new(),
                unicode: true,
            },
            Some(80),
        );
        // 断点续传从 40 MiB 开始，1 秒新增 5 MiB，剩余 10 MiB 的 ETA 必须为 2s（而非被旧 40 MiB 拉偏成 1s）。
        renderer.on_progress_at(
            UpgradeProgress::DownloadProgress {
                downloaded: 40 * mib,
                total: Some(total),
            },
            t0,
        );
        renderer.on_progress_at(
            UpgradeProgress::DownloadProgress {
                downloaded: 45 * mib,
                total: Some(total),
            },
            t0 + Duration::from_secs(1),
        );
        // 模拟 416 重启回到 0 字节，随后 2 秒下载 11 MiB，剩余 44 MiB 的 ETA 应为 8s。
        renderer.on_progress_at(
            UpgradeProgress::DownloadProgress {
                downloaded: 0,
                total: Some(total),
            },
            t0 + Duration::from_secs(2),
        );
        renderer.on_progress_at(
            UpgradeProgress::DownloadProgress {
                downloaded: 11 * mib,
                total: Some(total),
            },
            t0 + Duration::from_secs(4),
        );
        renderer.finish_bar();

        let raw = String::from_utf8(renderer.into_inner()).unwrap();
        // NO_COLOR 模式下不输出任何颜色转义（仅允许清行 \x1b[K）。
        assert!(!raw.contains("\x1b[38;"));
        assert!(!raw.contains("\x1b[0m"));
        let plain = strip_ansi(&raw);
        let frames: Vec<&str> = plain
            .trim_end_matches('\n')
            .split('\r')
            .filter(|s| !s.is_empty())
            .collect();
        assert!(
            frames[1].ends_with("45.00 MiB/55.00 MiB (2s)"),
            "{}",
            frames[1]
        );
        assert!(
            frames[3].ends_with("11.00 MiB/55.00 MiB (8s)"),
            "{}",
            frames[3]
        );
    }

    #[test]
    fn non_tty_skips_download_progress_and_emits_zero_control_codes() {
        let mut renderer = bar::UpgradeProgressRenderer::new(
            Vec::<u8>::new(),
            LocaleContext::default(),
            false,
            brand_theme(),
            Some(80),
        );
        renderer.on_progress(UpgradeProgress::Downloading);
        renderer.on_progress(UpgradeProgress::DownloadProgress {
            downloaded: 1024,
            total: Some(2048),
        });
        renderer.on_progress(UpgradeProgress::DownloadProgress {
            downloaded: 2048,
            total: Some(2048),
        });
        renderer.on_progress(UpgradeProgress::Verifying);
        renderer.finish_bar();

        let output = String::from_utf8(renderer.into_inner()).unwrap();
        assert!(!output.contains(['\x1b', '\r']));
        assert_eq!(
            output,
            "⟳ Downloading upgrade...\n⟳ Verifying signature and checksum...\n"
        );
    }

    #[test]
    fn narrow_terminal_unknown_total_ascii_fallback_and_error_newline_are_safe() {
        let t0 = Instant::now();
        // 窄终端（40 列）+ ASCII 回退 + 未知总长度 + 中途失败 finish_bar 补换行。
        let mut renderer = bar::UpgradeProgressRenderer::new(
            Vec::<u8>::new(),
            LocaleContext::default(),
            true,
            UpgradeBarTheme {
                fill_ansi: String::new(),
                track_ansi: String::new(),
                unicode: false,
            },
            Some(40),
        );
        renderer.on_progress_at(
            UpgradeProgress::DownloadProgress {
                downloaded: 2 * 1024 * 1024,
                total: None,
            },
            t0,
        );
        renderer.on_progress_at(
            UpgradeProgress::DownloadProgress {
                downloaded: 4 * 1024 * 1024,
                total: None,
            },
            t0 + Duration::from_secs(3),
        );
        renderer.finish_bar();

        let raw = String::from_utf8(renderer.into_inner()).unwrap();
        assert!(raw.ends_with('\n'), "interrupted bar must end with newline");
        let plain = strip_ansi(&raw);
        let frames: Vec<&str> = plain
            .trim_end_matches('\n')
            .split('\r')
            .filter(|s| !s.is_empty())
            .collect();
        assert!(frames[1].contains("======"));
        assert!(frames[1].contains('-'));
        assert!(frames[1].ends_with("4.00 MiB (3s)"));
        assert!(
            frames.iter().all(|frame| frame.chars().count() <= 40),
            "bar must never wrap past terminal width: {frames:?}"
        );
    }
}

#[cfg(test)]
mod language_tests {
    use super::*;
    use clat::client_ports::presentation::Locale;
    #[test]
    fn upgrade_progress_keeps_versions_and_outcomes_across_three_interface_languages() {
        for locale in [Locale::English, Locale::Simplified, Locale::Traditional] {
            let locale = LocaleContext::new(locale);
            let found = progress_line_localized(
                UpgradeProgress::Found {
                    tag: "v2.2.0".into(),
                },
                locale,
            )
            .unwrap();
            assert!(found.contains("v2.2.0"));
            assert!(!found.contains(['\x1b', '\r', '\n']));
            let available = outcome_lines_localized(
                UpgradeOutcome::Available {
                    tag: "v2.2.0".into(),
                },
                locale,
            );
            assert!(available[0].contains("clat upgrade"));
            let installed = outcome_lines_localized(
                UpgradeOutcome::Installed {
                    tag: "v2.2.0".into(),
                },
                locale,
            );
            assert_ne!(installed, available);
            if locale.locale != Locale::English {
                assert!(!found.contains("Found new version"));
                assert!(!installed[0].contains("Restart running CLAT"));
            }
        }
    }
}
