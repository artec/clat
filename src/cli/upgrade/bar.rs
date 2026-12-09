//! 终端升级下载进度条渲染器（Grok 同款细线风格，使用 CLAT 当前主题色）。

use clat::client_ports::presentation::LocaleContext;
use clat::client_ports::upgrade::UpgradeProgress;
use clat::tui::UpgradeBarTheme;
use std::io::Write;
use std::time::{Duration, Instant};

const DEFAULT_BAR_WIDTH: usize = 30;
const MIN_BAR_WIDTH: usize = 4;
const INDETERMINATE_PULSE_WIDTH: usize = 6;
const MIN_ETA_SAMPLE: Duration = Duration::from_millis(100);
const MAX_ETA_SECONDS: f64 = 359_999.0;
const ANSI_RESET: &str = "\x1b[0m";

/// 记录单次下载的起点、起始字节（避免断点续传旧前缀扭曲速度）与滑块步进。
pub(super) struct DownloadBarState {
    started_at: Instant,
    session_start_bytes: u64,
    step: usize,
}

impl DownloadBarState {
    fn new(downloaded: u64, now: Instant) -> Self {
        Self {
            started_at: now,
            session_start_bytes: downloaded,
            step: 0,
        }
    }

    fn update(&mut self, downloaded: u64, now: Instant) {
        // 例如服务器返回 416 后删除旧前缀从 0 重下时，重新建立本次会话测速基准。
        if downloaded < self.session_start_bytes {
            self.started_at = now;
            self.session_start_bytes = downloaded;
            self.step = 0;
        } else {
            self.step = self.step.wrapping_add(1);
        }
    }

    fn eta_label(&self, downloaded: u64, total: Option<u64>, now: Instant) -> String {
        let elapsed = now.saturating_duration_since(self.started_at);
        match total {
            Some(total) if total > 0 && downloaded >= total => format_duration(elapsed.as_secs()),
            Some(total) => {
                let delta = downloaded.saturating_sub(self.session_start_bytes);
                if delta == 0 || elapsed < MIN_ETA_SAMPLE {
                    return "--".into();
                }
                let rate = (delta as f64) / elapsed.as_secs_f64();
                if rate <= 0.0 {
                    return "--".into();
                }
                let remaining = total.saturating_sub(downloaded) as f64;
                let eta_secs = (remaining / rate).ceil().clamp(0.0, MAX_ETA_SECONDS) as u64;
                format_duration(eta_secs)
            }
            None => format_duration(elapsed.as_secs()),
        }
    }
}

/// 升级过程终端渲染器：TTY 下在下载阶段原地绘制主题色细线进度条，
/// 非 TTY 管道保持纯换行文本且零控制字符。
pub(super) struct UpgradeProgressRenderer<W: Write> {
    output: W,
    locale: LocaleContext,
    tty: bool,
    theme: UpgradeBarTheme,
    fixed_width: Option<usize>,
    bar_active: bool,
    download: Option<DownloadBarState>,
}

impl<W: Write> UpgradeProgressRenderer<W> {
    pub(super) fn new(
        output: W,
        locale: LocaleContext,
        tty: bool,
        theme: UpgradeBarTheme,
        fixed_width: Option<usize>,
    ) -> Self {
        Self {
            output,
            locale,
            tty,
            theme,
            fixed_width,
            bar_active: false,
            download: None,
        }
    }

    pub(super) fn on_progress(&mut self, phase: UpgradeProgress) {
        self.on_progress_at(phase, Instant::now());
    }

    pub(super) fn on_progress_at(&mut self, phase: UpgradeProgress, now: Instant) {
        match phase {
            UpgradeProgress::DownloadProgress { downloaded, total } => {
                if !self.tty {
                    return;
                }
                let width = self.terminal_width();
                let state = match self.download.as_mut() {
                    Some(state) => {
                        state.update(downloaded, now);
                        state
                    }
                    None => self.download.insert(DownloadBarState::new(downloaded, now)),
                };
                let line = render_bar_line(downloaded, total, state, now, width, &self.theme);
                // 回到行首并清除残留字符，避免 ETA 文案变短后尾部出现旧字符。
                let _ = write!(self.output, "\r{line}\x1b[K");
                let _ = self.output.flush();
                self.bar_active = true;
            }
            other => {
                self.finish_bar();
                if let Some(line) = super::progress_line_localized(other, self.locale) {
                    super::write_line(&mut self.output, &line);
                }
            }
        }
    }

    /// 结束当前行内进度条并补换行，确保后续阶段或错误输出从新行起始。
    pub(super) fn finish_bar(&mut self) {
        if self.bar_active {
            let _ = writeln!(self.output);
            let _ = self.output.flush();
            self.bar_active = false;
        }
        self.download = None;
    }

    pub(super) fn write_line(&mut self, line: &str) {
        self.finish_bar();
        super::write_line(&mut self.output, line);
    }

    fn terminal_width(&self) -> usize {
        self.fixed_width.unwrap_or_else(|| {
            crossterm::terminal::size()
                .ok()
                .map(|(cols, _)| usize::from(cols))
                .filter(|&cols| cols > 0)
                .unwrap_or(80)
        })
    }

    #[cfg(test)]
    pub(super) fn into_inner(self) -> W {
        self.output
    }
}

/// 渲染单行下载进度条（不含 `\r` 与末尾换行）：
/// `  ━━━━━━━━━━━━━━━━━━━━━━━╸────── 48.25 MiB/55.31 MiB (2s)`
pub(super) fn render_bar_line(
    downloaded: u64,
    total: Option<u64>,
    state: &DownloadBarState,
    now: Instant,
    term_width: usize,
    theme: &UpgradeBarTheme,
) -> String {
    let eta = state.eta_label(downloaded, total, now);
    let suffix = match total {
        Some(total) => format!(
            "{}/{} ({eta})",
            format_bytes(downloaded),
            format_bytes(total)
        ),
        None => format!("{} ({eta})", format_bytes(downloaded)),
    };
    let reserved = 2 + 1 + suffix.len();
    let available = term_width.saturating_sub(reserved);
    if available < MIN_BAR_WIDTH {
        return format!("  {suffix}");
    }
    let bar_width = available.min(DEFAULT_BAR_WIDTH);
    let bar = match total {
        Some(total) => render_determinate_bar(bar_width, downloaded, total, theme),
        None => render_indeterminate_bar(bar_width, state.step, theme),
    };
    format!("  {bar} {suffix}")
}

fn render_determinate_bar(
    bar_width: usize,
    downloaded: u64,
    total: u64,
    theme: &UpgradeBarTheme,
) -> String {
    let (full_ch, half_ch, empty_ch) = bar_glyphs(theme.unicode);
    let max_half = bar_width * 2;
    let half_steps = if total == 0 {
        0
    } else if downloaded >= total {
        max_half
    } else {
        let ratio = (downloaded as f64) / (total as f64);
        let rounded = (ratio * (max_half as f64)).round() as usize;
        rounded.min(max_half.saturating_sub(1))
    };
    let full = half_steps / 2;
    let has_half = (half_steps % 2) == 1 && full < bar_width;
    let empty = bar_width.saturating_sub(full + usize::from(has_half));

    let mut out = String::new();
    if full > 0 || has_half {
        push_colored(&mut out, &theme.fill_ansi, |buf| {
            for _ in 0..full {
                buf.push(full_ch);
            }
            if has_half {
                buf.push(half_ch);
            }
        });
    }
    if empty > 0 {
        push_colored(&mut out, &theme.track_ansi, |buf| {
            for _ in 0..empty {
                buf.push(empty_ch);
            }
        });
    }
    out
}

fn render_indeterminate_bar(bar_width: usize, step: usize, theme: &UpgradeBarTheme) -> String {
    let (full_ch, _, empty_ch) = bar_glyphs(theme.unicode);
    let pulse = INDETERMINATE_PULSE_WIDTH.min(bar_width.max(1));
    let span = bar_width.saturating_sub(pulse);
    let start = if span == 0 {
        0
    } else {
        let cycle = span * 2;
        let offset = step % cycle;
        if offset <= span {
            offset
        } else {
            cycle - offset
        }
    };
    let tail = bar_width.saturating_sub(start + pulse);

    let mut out = String::new();
    if start > 0 {
        push_colored(&mut out, &theme.track_ansi, |buf| {
            for _ in 0..start {
                buf.push(empty_ch);
            }
        });
    }
    push_colored(&mut out, &theme.fill_ansi, |buf| {
        for _ in 0..pulse {
            buf.push(full_ch);
        }
    });
    if tail > 0 {
        push_colored(&mut out, &theme.track_ansi, |buf| {
            for _ in 0..tail {
                buf.push(empty_ch);
            }
        });
    }
    out
}

fn bar_glyphs(unicode: bool) -> (char, char, char) {
    if unicode {
        ('━', '╸', '─')
    } else {
        ('=', '>', '-')
    }
}

fn push_colored(out: &mut String, ansi: &str, write_segment: impl FnOnce(&mut String)) {
    if !ansi.is_empty() {
        out.push_str(ansi);
    }
    write_segment(out);
    if !ansi.is_empty() {
        out.push_str(ANSI_RESET);
    }
}

pub(super) fn format_bytes(bytes: u64) -> String {
    const KIB: f64 = 1024.0;
    const MIB: f64 = KIB * 1024.0;
    const GIB: f64 = MIB * 1024.0;
    if bytes < 1024 {
        format!("{bytes} B")
    } else if (bytes as f64) < MIB {
        format!("{:.2} KiB", (bytes as f64) / KIB)
    } else if (bytes as f64) < GIB {
        format!("{:.2} MiB", (bytes as f64) / MIB)
    } else {
        format!("{:.2} GiB", (bytes as f64) / GIB)
    }
}

pub(super) fn format_duration(secs: u64) -> String {
    if secs < 60 {
        format!("{secs}s")
    } else if secs < 3600 {
        format!("{}m {:02}s", secs / 60, secs % 60)
    } else {
        format!("{}h {:02}m", secs / 3600, (secs % 3600) / 60)
    }
}
