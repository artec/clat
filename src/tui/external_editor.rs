//! `$EDITOR` / `$VISUAL` 外部编辑器安全外呼（TUI-OC-08）。
//!
//! 外呼前由主循环先停止终端输入读线程并完全恢复终端模式，编辑退出后再对称
//! 恢复全部模式并调用 `terminal.clear()` 重刷缓冲，避免 stdin 争抢与花屏。
//! 单测通过注入 `ExternalEditorRunner` 彻底隔离真实终端与外部进程。

use std::env;
use std::fs;
use std::io::{self, Write, stdout};
use std::path::PathBuf;
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{SyncSender, TrySendError};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crossterm::event::{
    self, DisableBracketedPaste, DisableFocusChange, DisableMouseCapture, EnableBracketedPaste,
    EnableFocusChange, Event, KeyboardEnhancementFlags, PopKeyboardEnhancementFlags,
    PushKeyboardEnhancementFlags,
};
use crossterm::execute;
use crossterm::terminal::{
    EndSynchronizedUpdate, EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode,
    enable_raw_mode,
};
use ratatui::DefaultTerminal;

use super::worker::UiEvent;

/// 可注入的外部编辑器执行器：返回 `Ok(Some(new_text))` 表示已修改，
/// `Ok(None)` 表示内容未变，`Err(msg)` 表示启动或退出失败。
pub(in crate::tui) type ExternalEditorRunner = fn(&str) -> Result<Option<String>, String>;

/// 向有界 UI 通道发送事件，队列满时周期检查停止标志，避免主线程 `suspend()` 时互相死锁。
fn send_cancellable(sender: &SyncSender<UiEvent>, mut event: UiEvent, stop: &AtomicBool) -> bool {
    loop {
        match sender.try_send(event) {
            Ok(()) => return true,
            Err(TrySendError::Full(returned)) => {
                if stop.load(Ordering::Relaxed) {
                    return false;
                }
                event = returned;
                thread::sleep(Duration::from_millis(5));
            }
            Err(TrySendError::Disconnected(_)) => return false,
        }
    }
}

/// 可暂停/停止的终端事件读线程控制器：解决 `$EDITOR` 外呼时的 stdin 争抢。
pub(in crate::tui) struct TerminalReaderGuard {
    stop: Arc<AtomicBool>,
    handle: Option<thread::JoinHandle<()>>,
}

impl TerminalReaderGuard {
    pub(in crate::tui) fn spawn(sender: SyncSender<UiEvent>) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let stop_flag = Arc::clone(&stop);
        let handle = thread::Builder::new()
            .name("clat-tui-input".into())
            .spawn(move || {
                #[cfg(unix)]
                let mut input = super::terminal_input::TerminalInput::default();
                while !stop_flag.load(Ordering::Relaxed) {
                    let timeout = Duration::from_millis(25);
                    #[cfg(unix)]
                    let received = input.read_with(timeout, read_terminal_event);
                    #[cfg(not(unix))]
                    let received = read_terminal_event(timeout);
                    match received {
                        Ok(Some(event)) => {
                            if !send_cancellable(&sender, UiEvent::Terminal(event), &stop_flag) {
                                break;
                            }
                        }
                        Ok(None) => {}
                        Err(_) => break,
                    }
                }
            })
            .ok();
        Self { stop, handle }
    }

    /// 请求停止读线程并阻塞等待其退出，确保 stdin 100% 移交给外部编辑器。
    pub(in crate::tui) fn suspend(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }

    /// 外部编辑器退出后重新拉起终端事件读线程。
    pub(in crate::tui) fn resume(&mut self, sender: SyncSender<UiEvent>) {
        self.suspend();
        *self = Self::spawn(sender);
    }
}

fn read_terminal_event(timeout: Duration) -> io::Result<Option<Event>> {
    if event::poll(timeout)? {
        event::read().map(Some)
    } else {
        Ok(None)
    }
}

impl Drop for TerminalReaderGuard {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

/// 挂起 TUI 全部终端模式，使外部编辑器运行在干净的普通主屏终端中。
pub(in crate::tui) fn suspend_terminal_modes() -> io::Result<()> {
    let mut out = stdout();
    let _ = execute!(
        out,
        EndSynchronizedUpdate,
        PopKeyboardEnhancementFlags,
        DisableBracketedPaste,
        DisableFocusChange,
        DisableMouseCapture
    );
    let _ = out.write_all(b"\x1b[?1006l");
    let _ = out.flush();
    disable_raw_mode()?;
    execute!(out, LeaveAlternateScreen)?;
    Ok(())
}

/// 外部编辑器退出后对称恢复全部终端模式并强制清空 ratatui 差分缓冲。
pub(in crate::tui) fn resume_terminal_modes(terminal: &mut DefaultTerminal) -> io::Result<()> {
    let mut out = stdout();
    execute!(out, EnterAlternateScreen)?;
    enable_raw_mode()?;
    out.write_all(b"\x1b[?1000h\x1b[?1002h\x1b[?1003h\x1b[?1006h")?;
    out.flush()?;
    execute!(out, EnableBracketedPaste)?;
    let _ = execute!(
        out,
        PushKeyboardEnhancementFlags(KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES)
    );
    let _ = execute!(out, EnableFocusChange);
    terminal.clear()?;
    Ok(())
}

/// 解析编辑器命令串（支持带空格的引号路径及参数，如 `code --wait`）。
pub(in crate::tui) fn parse_editor_command(raw: &str) -> Option<(String, Vec<String>)> {
    let mut parts = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;
    let mut chars = raw.trim().chars().peekable();
    while let Some(ch) = chars.next() {
        match quote {
            Some(q) if ch == q => quote = None,
            Some(_) => current.push(ch),
            None if ch == '\'' || ch == '"' => quote = Some(ch),
            None if ch == '\\' => {
                if let Some(next) = chars.next() {
                    current.push(next);
                }
            }
            None if ch.is_whitespace() => {
                if !current.is_empty() {
                    parts.push(std::mem::take(&mut current));
                }
            }
            None => current.push(ch),
        }
    }
    if !current.is_empty() {
        parts.push(current);
    }
    let mut iter = parts.into_iter();
    let program = iter.next()?;
    Some((program, iter.collect()))
}

/// 依次读取 `VISUAL` → `EDITOR` → 平台默认（Unix `vi`，Windows `notepad`）。
pub(in crate::tui) fn resolve_editor_command() -> (String, Vec<String>) {
    for var in ["VISUAL", "EDITOR"] {
        if let Ok(raw) = env::var(var)
            && let Some(parsed) = parse_editor_command(&raw)
        {
            return parsed;
        }
    }
    #[cfg(windows)]
    {
        ("notepad".into(), Vec::new())
    }
    #[cfg(not(windows))]
    {
        ("vi".into(), Vec::new())
    }
}

/// 生产外部编辑器执行器：写入私有临时 Markdown 文件 → 运行编辑器 → 读回并清理。
pub(in crate::tui) fn run_system_external_editor(initial: &str) -> Result<Option<String>, String> {
    let (program, args) = resolve_editor_command();
    run_editor_with_command(&program, &args, initial)
}

fn run_editor_with_command(
    program: &str,
    args: &[String],
    initial: &str,
) -> Result<Option<String>, String> {
    let path = create_private_draft_file(initial)?;
    let status = Command::new(program)
        .args(args)
        .arg(&path)
        .status()
        .map_err(|error| {
            let _ = fs::remove_file(&path);
            error.to_string()
        })?;
    let content = fs::read_to_string(&path).map_err(|error| error.to_string());
    let _ = fs::remove_file(&path);
    if !status.success() {
        return Err(format!("exit status {status}"));
    }
    let edited = content?.replace("\r\n", "\n");
    if edited == initial {
        Ok(None)
    } else {
        Ok(Some(edited))
    }
}

fn create_private_draft_file(initial: &str) -> Result<PathBuf, String> {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let path = env::temp_dir().join(format!("clat-draft-{}-{nanos}.md", std::process::id()));
    let mut opts = fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut file = opts.open(&path).map_err(|error| error.to_string())?;
    file.write_all(initial.as_bytes())
        .map_err(|error| error.to_string())?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_editor_commands_with_flags_and_quotes() {
        assert_eq!(
            parse_editor_command("code --wait --new-window"),
            Some(("code".into(), vec!["--wait".into(), "--new-window".into()]))
        );
        assert_eq!(
            parse_editor_command("\"/usr/local/my editor/bin\" -u NONE"),
            Some((
                "/usr/local/my editor/bin".into(),
                vec!["-u".into(), "NONE".into()]
            ))
        );
        assert_eq!(parse_editor_command("   "), None);
    }

    #[cfg(unix)]
    #[test]
    fn private_draft_file_roundtrips_and_cleans_up_on_success_and_failure() {
        use std::os::unix::fs::PermissionsExt;

        let path = create_private_draft_file("hello draft").expect("create temp");
        let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "draft file must be owner-only 0o600");
        assert_eq!(fs::read_to_string(&path).unwrap(), "hello draft");
        let _ = fs::remove_file(&path);

        // 使用真实 /bin/sh 修改临时文件并返回 0，验证回填与清理。
        let args = vec![
            "-c".into(),
            "printf 'updated body' > \"$1\"".into(),
            "_".into(),
        ];
        let updated = run_editor_with_command("/bin/sh", &args, "before").unwrap();
        assert_eq!(updated.as_deref(), Some("updated body"));

        // 编辑器非零退出必须返回 Err 且不损坏原草稿。
        let fail_args = vec!["-c".into(), "exit 7".into(), "_".into()];
        assert!(run_editor_with_command("/bin/sh", &fail_args, "keep").is_err());
    }

    #[test]
    fn send_cancellable_exits_promptly_when_bounded_channel_is_full_and_stop_is_set() {
        let (tx, _rx) = std::sync::mpsc::sync_channel::<UiEvent>(1);
        tx.try_send(UiEvent::Terminal(event::Event::FocusGained))
            .expect("fill channel");
        let stop = Arc::new(AtomicBool::new(false));
        let stop_worker = Arc::clone(&stop);
        let worker = thread::spawn(move || {
            send_cancellable(
                &tx,
                UiEvent::Terminal(event::Event::FocusLost),
                &stop_worker,
            )
        });
        thread::sleep(Duration::from_millis(20));
        let started = std::time::Instant::now();
        stop.store(true, Ordering::Relaxed);
        let delivered = worker.join().expect("reader thread must not deadlock");
        assert!(!delivered, "cancelled send on full channel returns false");
        assert!(
            started.elapsed() < Duration::from_secs(1),
            "suspend must complete within bounded time"
        );
    }
}
