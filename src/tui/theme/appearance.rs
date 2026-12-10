use super::*;
use clat_core::client_ports::presentation::{
    load_ui_preferences, save_ui_preferences, terminal_preferences_path,
};
use serde_json::Value;
use std::{io::Write, path::PathBuf, time::Duration};

pub(crate) struct Appearance {
    pub preference: ThemePreference,
    pub compact: bool,
    pub timeline: bool,
    pub side_pane: bool,
    pub sticky: bool,
    pub path: Option<PathBuf>,
    pub dark: ThemeMode,
    pub light: ThemeMode,
    pub wheel_rows: usize,
    pub reduce_motion: bool,
    pub completion_bell: bool,
    /// Question timestamps from today. False keeps `HH:MM`.
    pub hour12: bool,
    watcher: Option<std::sync::mpsc::Sender<()>>,
}

impl Default for Appearance {
    fn default() -> Self {
        Self {
            preference: ThemePreference::Auto,
            compact: false,
            timeline: true,
            side_pane: true,
            sticky: true,
            path: None,
            dark: ThemeMode::Dark,
            light: ThemeMode::Light,
            wheel_rows: 2,
            reduce_motion: false,
            completion_bell: true,
            hour12: false,
            watcher: None,
        }
    }
}
impl Appearance {
    pub fn load(path: Option<PathBuf>) -> Self {
        let path = path.or_else(|| terminal_preferences_path().ok());
        let mut prefs = Self::read(path);
        if let Some(pref) = std::env::var("CLAT_TUI_THEME")
            .ok()
            .as_deref()
            .and_then(parse_theme_preference)
        {
            prefs.preference = pref
        }
        prefs
    }
    pub fn read(path: Option<PathBuf>) -> Self {
        let data = path
            .as_ref()
            .and_then(|p| load_ui_preferences(p).ok())
            .unwrap_or_default();
        let pref = |key: &str| data[key].as_str().and_then(parse_theme_preference);
        let mapping = |key, default| match pref(key) {
            Some(ThemePreference::Fixed(k)) if k.supported() => k,
            _ => default,
        };
        Self {
            path,
            preference: pref("tuiTheme").unwrap_or(ThemePreference::Auto),
            dark: mapping("tuiAutoDarkTheme", ThemeMode::Dark),
            light: mapping("tuiAutoLightTheme", ThemeMode::Light),
            compact: data["tuiCompact"].as_bool().unwrap_or(false),
            sticky: data["tuiStickyHeader"].as_bool().unwrap_or(true),
            timeline: data["tuiShowTimeline"].as_bool().unwrap_or(true),
            side_pane: data["tuiSidePane"].as_bool().unwrap_or(true),
            wheel_rows: data["tuiWheelRows"].as_u64().unwrap_or(2).clamp(1, 12) as usize,
            reduce_motion: data["tuiReduceMotion"].as_bool().unwrap_or(false),
            completion_bell: data["tuiCompletionBell"].as_bool().unwrap_or(true),
            hour12: data["tuiClock"].as_str() == Some("12"),
            watcher: None,
        }
    }
    pub fn resolve(&self, pref: ThemePreference) -> ThemeMode {
        match pref {
            ThemePreference::Fixed(k) if k.supported() => k,
            _ if detected_mode() == ThemeMode::Light => self.light,
            _ => self.dark,
        }
    }
    pub fn save(&self, patch: Value) -> Result<(), String> {
        if let Some(path) = &self.path {
            save_ui_preferences(path, &patch)
        } else {
            terminal_preferences_path().and_then(|p| save_ui_preferences(&p, &patch))
        }
    }
    pub fn watch(&mut self, ui: Option<std::sync::mpsc::SyncSender<crate::tui::UiEvent>>) {
        self.watcher = None;
        if self.preference != ThemePreference::Auto {
            return;
        }
        let Some(ui) = ui else { return };
        let (tx, rx) = std::sync::mpsc::channel();
        self.watcher = Some(tx);
        let mut last = Some(detected_mode());
        std::thread::spawn(move || {
            while matches!(
                rx.recv_timeout(Duration::from_secs(5)),
                Err(std::sync::mpsc::RecvTimeoutError::Timeout)
            ) {
                let mode = system_mode();
                if mode != last
                    && let Some(kind) = mode
                    && ui.send(crate::tui::UiEvent::Appearance(kind)).is_err()
                {
                    break;
                }
                last = mode;
            }
        });
    }
}
#[cfg(any(target_os = "macos", windows))]
pub(in crate::tui) fn system_mode() -> Option<ThemeMode> {
    use std::process::{Command, Stdio};
    #[cfg(target_os = "macos")]
    let (bin, args) = (
        "/usr/bin/defaults",
        &["read", "-g", "AppleInterfaceStyle"][..],
    );
    #[cfg(windows)]
    let (bin, args) = (
        "reg",
        &[
            r"query",
            r"HKCU\Software\Microsoft\Windows\CurrentVersion\Themes\Personalize",
            "/v",
            "AppsUseLightTheme",
        ][..],
    );
    let mut child = Command::new(bin)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let until = std::time::Instant::now() + Duration::from_millis(200);
    while child.try_wait().ok()?.is_none() {
        if std::time::Instant::now() >= until {
            let _ = child.kill();
            let _ = child.wait();
            return None;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    let output = child.wait_with_output().ok()?;
    let text = String::from_utf8_lossy(&output.stdout);
    #[cfg(windows)]
    if !output.status.success() {
        return None;
    }
    Some(
        if text.trim().eq_ignore_ascii_case("dark") || text.trim_end().ends_with("0x0") {
            ThemeMode::Dark
        } else {
            ThemeMode::Light
        },
    )
}
#[cfg(not(any(target_os = "macos", windows)))]
pub(in crate::tui) fn system_mode() -> Option<ThemeMode> {
    if let Ok(t) = std::env::var("GTK_THEME") {
        return Some(if t.to_lowercase().contains("dark") {
            ThemeMode::Dark
        } else {
            ThemeMode::Light
        });
    }
    None
}

pub fn cursor_sequence(kind: ThemeMode, depth: ColorLevel) -> Option<String> {
    if kind == ThemeMode::Terminal || depth == ColorLevel::None {
        return None;
    }
    let Color::Rgb(r, g, b) = Palette::new(kind, ColorLevel::TrueColor).accent_user else {
        return None;
    };
    Some(format!("\x1b]12;#{r:02x}{g:02x}{b:02x}\x1b\\"))
}
static CURSOR_SET: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
pub fn reset_cursor() {
    if CURSOR_SET.swap(false, std::sync::atomic::Ordering::AcqRel) {
        let _ = std::io::stdout().lock().write_all(b"\x1b]112\x1b\\");
        let _ = std::io::stdout().flush();
    }
}
pub fn emit_cursor() {
    if cfg!(test) || !std::io::stdout().is_terminal() {
        return;
    }
    if let Some(seq) = cursor_sequence(current_mode(), level()) {
        let mut out = std::io::stdout().lock();
        CURSOR_SET.store(true, std::sync::atomic::Ordering::Release);
        let _ = out.write_all(seq.as_bytes());
        let _ = out.flush();
    } else {
        reset_cursor()
    }
}
