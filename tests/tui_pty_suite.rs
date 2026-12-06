#![cfg(unix)]

#[path = "common/tui_pty.rs"]
mod tui_pty;
use tui_pty::screen::Screen;
use tui_pty::{
    EXIT_WAIT, Fixture, PtySession, RENDER_WAIT, find, spawn_clat_on_pty_sized,
    spawn_clat_with_pty_input, trust,
};

const F6: &[u8] = b"\x1b[17~";
const CTRL_C: &[u8] = b"\x03";
const ESC: &[u8] = b"\x1b";

fn open(fixture: &Fixture, cols: u16, rows: u16) -> PtySession {
    let session = spawn_clat_on_pty_sized(&fixture.home, &fixture.project, cols, rows);
    trust(&session);
    session
}

fn screen_at(session: &PtySession, stage: &str, good: impl Fn(&Screen) -> bool) {
    session.wait_for_screen(RENDER_WAIT, stage, good);
}

fn clean_exit(session: &mut PtySession) {
    let status = session
        .wait_exit(EXIT_WAIT)
        .expect("clat should exit within five seconds");
    assert!(status.success(), "{status}");
    session.wait_for_output(
        |bytes| {
            let exit = find(bytes, b"\x1b[?1049l")?;
            find(&bytes[exit..], b"\x1b[?25h").map(|_| ())
        },
        EXIT_WAIT,
        "alternate screen and cursor restored",
    );
}

#[test]
fn pty_boot_and_clean_exit_restores_terminal_modes() {
    let fixture = Fixture::new();
    let mut session = open(&fixture, 100, 28);
    session.send_bytes(b"/quit\r");
    clean_exit(&mut session);
}

#[test]
fn pty_command_palette_open_filter_and_close_without_input_leak() {
    let fixture = Fixture::new();
    let mut session = open(&fixture, 100, 28);
    session.send_bytes(b"\x10");
    screen_at(&session, "command palette", |screen| {
        screen.find("Command Palette").is_some()
    });
    session.send_bytes(b"compact");
    screen_at(&session, "palette filter", |screen| {
        screen.find("› compact").is_some() && screen.find("Toggle compact layout").is_some()
    });
    session.send_bytes(ESC);
    screen_at(&session, "palette closes without leaking query", |screen| {
        screen.find("Command Palette").is_none() && screen.find("› compact").is_none()
    });
    session.send_bytes(b"/quit\r");
    clean_exit(&mut session);
}

#[test]
fn pty_resize_switches_docked_workbench_and_compact_safely() {
    let fixture = Fixture::new();
    let mut session = open(&fixture, 140, 32);
    session.send_bytes(F6);
    screen_at(
        &session,
        "right inspector opens with single-row tabs",
        |screen| {
            screen.find("Turns").is_some_and(|(x, y)| x >= 73 && y <= 2)
                && screen.find("Plan").is_some_and(|(x, y)| x >= 73 && y <= 2)
                && screen.find("Quota").is_some_and(|(x, y)| x >= 73 && y <= 2)
        },
    );
    session.send_bytes(b"\x1cpane-focus-check");
    screen_at(
        &session,
        "legacy Ctrl+backslash returns focus to the composer",
        |screen| screen.find("pane-focus-check").is_some_and(|(x, _)| x < 72),
    );
    session.send_bytes(b"\x15");
    session.send_bytes(F6);
    session.send_bytes(b"2");
    screen_at(&session, "plan tab selected", |screen| {
        screen.find("Plan").is_some_and(|(x, y)| {
            x >= 73
                && y <= 2
                && screen
                    .find("────")
                    .is_some_and(|(rx, ry)| rx == x && ry == y + 1)
        })
    });
    session.resize(80, 16);
    screen_at(
        &session,
        "centered plan view remains selected on resize",
        |screen| {
            screen
                .find("Plans and goals")
                .is_some_and(|(x, y)| (1..40).contains(&x) && y > 0)
        },
    );
    session.resize(140, 32);
    screen_at(&session, "plan restored to right inspector", |screen| {
        screen.find("Plan").is_some_and(|(x, y)| x >= 73 && y <= 2)
            && screen.find("Plans and goals").is_none()
    });
    session.send_bytes(ESC);
    screen_at(&session, "side pane dismissed", |screen| {
        screen.find("Quota").is_none()
    });
    session.send_bytes(b"/quit\r");
    clean_exit(&mut session);
}

#[test]
fn pty_split_wheel_keeps_the_dock_open_and_the_composer_clean() {
    use std::os::fd::AsRawFd;
    use std::time::Instant;

    let fixture = Fixture::new();
    let (mut session, input) = spawn_clat_with_pty_input(&fixture.home, &fixture.project, 140, 32);
    trust(&session);
    session.send_bytes(F6);
    screen_at(&session, "dock open before wheel", |screen| {
        screen.find("Turns").is_some_and(|(x, y)| x >= 73 && y <= 2)
            && screen.find("Quota").is_some_and(|(x, y)| x >= 73 && y <= 2)
    });
    session.send_bytes(ESC);
    // Wait for the reader to take the first byte before supplying its tail.
    // Two writes alone can still arrive together in one read.
    let deadline = Instant::now() + RENDER_WAIT;
    loop {
        let mut queued: libc::c_int = 0;
        assert_eq!(
            unsafe { libc::ioctl(input.as_raw_fd(), libc::FIONREAD, &raw mut queued) },
            0
        );
        if queued == 0 {
            break;
        }
        assert!(Instant::now() < deadline, "read the Escape prefix");
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    session.send_bytes(b"[<65;40;10M\x1csplit-wheel-draft");
    screen_at(&session, "draft after split wheel report", |screen| {
        screen.find("split-wheel-draft").is_some()
            && screen.find("Turns").is_some_and(|(x, y)| x >= 73 && y <= 2)
            && screen.find("[<65;40;10M").is_none()
    });
    session.send_bytes(F6);
    session.send_bytes(ESC);
    screen_at(&session, "genuine Escape closes the dock", |screen| {
        screen.find("split-wheel-draft").is_some() && screen.find("Quota").is_none()
    });
    session.send_bytes(b"\x15/quit\r");
    clean_exit(&mut session);
}

#[test]
fn pty_local_command_block_focus_and_viewer_roundtrip() {
    let fixture = Fixture::new();
    let message = "PTY transcript viewer fixture";
    seed_transcript(&fixture, message);
    let mut session = spawn_clat_on_pty_sized(&fixture.home, &fixture.project, 100, 28);
    screen_at(&session, "fixture conversation restored", |screen| {
        screen.find(message).is_some()
    });
    session.send_bytes(b"\x1bj");
    session.send_bytes(b"\x1bv");
    screen_at(&session, "focused block opens full viewer", |screen| {
        screen.find("c copy").is_some() && screen.find(message).is_some()
    });
    session.send_bytes(ESC);
    screen_at(&session, "viewer closes back to transcript", |screen| {
        screen.find("c copy").is_none() && screen.find(message).is_some()
    });
    session.send_bytes(ESC);
    screen_at(&session, "block focus clears", |screen| {
        screen.find("Project Write").is_some() && screen.find("j/k").is_none()
    });
    session.send_bytes(b"/help\r");
    screen_at(&session, "local help dialog", |screen| {
        screen.find("/help").is_some() && screen.find("[✗]").is_some()
    });
    session.send_bytes(ESC);
    screen_at(&session, "back to composer", |screen| {
        screen.find("[✗]").is_none()
    });
    session.send_bytes(b"/quit\r");
    clean_exit(&mut session);
}

fn seed_transcript(fixture: &Fixture, message: &str) {
    use clat_core::application::{ApplicationRunRequest, BootstrapApplication};
    use clat_core::message::PendingMessage;
    use clat_core::test_support::{
        SharedEvents, TestBehavior, TestProviderPlugin, configure_test_model,
    };
    use clat_core::{CancelToken, PermissionDecision, PermissionRequest, Project};
    use std::sync::{Arc, mpsc};

    let mut app =
        BootstrapApplication::open(Project::new(&fixture.project), fixture.home.join(".clat"))
            .unwrap()
            .with_permission_modes()
            .authorize_and_mount_with_provider(Arc::new(TestProviderPlugin {
                behavior: TestBehavior::Success,
            }))
            .unwrap();
    configure_test_model(&app);
    let (completion, received) = mpsc::channel();
    app.start_run(ApplicationRunRequest {
        message: PendingMessage::text(message),
        approver: Arc::new(
            |_: PermissionRequest, _: &CancelToken| PermissionDecision::Deny {
                reason: "PTY fixture only seeds chat text".into(),
            },
        ),
        asker: None,
        events: Box::new(SharedEvents(Arc::default())),
        completion,
    })
    .unwrap();
    received
        .recv_timeout(RENDER_WAIT)
        .expect("fixture run completes")
        .unwrap();
    app.close().expect("fixture session persisted");
}

#[test]
fn pty_ctrl_c_during_open_modal_exits_promptly_without_hang() {
    let fixture = Fixture::new();
    let mut session = open(&fixture, 100, 28);
    session.send_bytes(F6);
    screen_at(&session, "modal open when interrupted", |screen| {
        screen.find("Conversation turns").is_some()
    });
    session.send_bytes(CTRL_C);
    clean_exit(&mut session);
}
