use ratatui::style::{Color, Modifier, Style};
use std::io::IsTerminal;
pub(crate) mod appearance;
mod color_support;
#[cfg(test)]
pub(super) fn test_color_level(level: ColorLevel) {
    color_support::TEST_LEVEL.set(level);
    set_mode(current_mode());
}
mod palette;
pub(crate) use color_support::{ColorLevel, level, quantize};
pub(crate) use palette::Palette;

/// 终端主题明暗模式。
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum ThemeMode {
    #[default]
    Dark,
    Light,
    TokyoNight,
    RosePine,
    Oscura,
    Terminal,
}

/// 用户的主题偏好（环境变量或 `/theme` 参数）。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ThemePreference {
    Auto,
    Fixed(ThemeMode),
}
impl ThemeMode {
    pub const ALL: [Self; 6] = [
        Self::Dark,
        Self::Light,
        Self::TokyoNight,
        Self::RosePine,
        Self::Oscura,
        Self::Terminal,
    ];
    pub fn id(self) -> &'static str {
        [
            "clat-night",
            "clat-day",
            "tokyo-night",
            "rose-pine",
            "oscura",
            "terminal",
        ][self as usize]
    }
    pub fn label_key(self) -> &'static str {
        [
            "tui.theme_clat_night",
            "tui.theme_clat_day",
            "tui.theme_tokyo_night",
            "tui.theme_rose_pine",
            "tui.theme_oscura",
            "tui.theme_terminal",
        ][self as usize]
    }
    pub fn supported(self) -> bool {
        !matches!(self, Self::TokyoNight | Self::RosePine | Self::Oscura)
            || level() == ColorLevel::TrueColor
    }
}
thread_local! {
    static ACTIVE: std::cell::Cell<ThemeMode> = const {std::cell::Cell::new(ThemeMode::Dark)};
    static PALETTE: std::cell::Cell<Palette> = std::cell::Cell::new(Palette::new(ThemeMode::Dark,level()));
    static DETECTED: std::cell::Cell<ThemeMode> = const {std::cell::Cell::new(ThemeMode::Dark)};
    static INITIALIZED: std::cell::Cell<bool> = const {std::cell::Cell::new(false)};
}
pub(crate) fn current_mode() -> ThemeMode {
    ACTIVE.get()
}
pub(crate) fn current() -> Palette {
    PALETTE.get()
}

pub(super) fn quota_color(remaining: f64, p: &Palette) -> Color {
    if remaining <= 5.0 {
        p.accent_error
    } else if remaining <= 20.0 {
        p.accent_warning
    } else {
        p.accent_brand
    }
}

pub(crate) fn set_mode(mode: ThemeMode) {
    ACTIVE.set(mode);
    PALETTE.set(Palette::new(mode, level()));
    INITIALIZED.set(true);
}
pub(crate) fn detected_mode() -> ThemeMode {
    DETECTED.get()
}
pub(crate) fn set_detected_mode(mode: ThemeMode) {
    DETECTED.set(mode);
}
pub(crate) enum Role {
    /// 纯粗体强调（对话框标题、头部标记、markdown 行内 bold）。
    Bold,
    /// 行内 italic。
    Italic,
    /// `Modifier::DIM` 退隐（弹窗提示行）。
    Dim,
    /// 退隐色（计时、分隔线、滚动条轨道）。
    Faint,
    /// `REVERSED`——选区高亮与列表选中共用。
    Selected,
    /// 用户消息整块底色。
    UserBlock,
    /// 用户消息 `❯ ` 前缀（叠加块背景）。
    UserMarker,
    /// 助手消息 `⏺ ` 前缀。
    AssistantMarker,
    ScrollTrack,
    ScrollThumb,
    /// markdown H1。
    HeadingPrimary,
    /// markdown H2。
    Heading,
    /// markdown H3。
    HeadingTertiary,
    /// markdown H4–H6。
    HeadingSubtle,
    ListBullet,
    QuoteBar,
    QuoteText,
    /// 行内与块级代码同款。
    Code,
    /// 代码块顶部语言标签栏。
    CodeHeader,
    /// 行内删除线。
    Strikethrough,
    /// 任务列表已完成勾选标记。
    TaskDone,
    /// 任务列表未完成勾选标记。
    TaskTodo,
    /// GitHub Alerts 五类提示块语义色。
    AlertInfo,
    AlertTip,
    AlertImportant,
    AlertWarning,
    AlertCaution,
    /// YAML Frontmatter 元信息行。
    Frontmatter,
    Link,
    /// 思考动画 spinner 的最低亮度帧（品牌例外）。
    ThinkingGlyph,
    /// 标题栏模型名段。
    ModelAccent,
    /// 欢迎页窄屏字标。
    Logo,
    /// 成功态（工具卡 ✓、settled 卡头）。
    Success,
    /// 警示态（pending 卡头）。
    Warning,
    /// 错误态（错误输出、被拒卡头）。
    Error,
    /// Diff 新增行。
    DiffAdded,
    /// Diff 删除行。
    DiffRemoved,
    /// Diff hunk 头部（`@@ ... @@`）。
    DiffHunk,
    /// Diff 行号槽。
    DiffGutter,
    /// Diff 上下文行。
    DiffContext,
    /// Goal 激活徽标。
    GoalBadge,
    /// Plan Mode 激活徽标。
    PlanBadge,
}

pub(crate) fn style(role: Role) -> Style {
    role_style(role, current())
}

#[cfg(test)]
fn style_for(role: Role, mode: ThemeMode) -> Style {
    role_style(role, Palette::new(mode, level()))
}

fn role_style(role: Role, p: Palette) -> Style {
    use Role::*;
    let s = Style::default();
    let bold = Modifier::BOLD;
    match role {
        Bold => s.add_modifier(bold),
        Italic => s.add_modifier(Modifier::ITALIC),
        Dim | Faint | Frontmatter | TaskTodo | DiffGutter => {
            s.fg(p.gray).add_modifier(if p.gray == Color::Reset {
                Modifier::DIM
            } else {
                Modifier::empty()
            })
        }
        Selected => p.selection(),
        UserBlock => s
            .fg(p.text_primary)
            .bg(p.bg_light)
            .add_modifier(if p.is_bandless() {
                bold
            } else {
                Modifier::empty()
            }),
        UserMarker => s.fg(p.accent_user).bg(p.bg_light).add_modifier(bold),
        AssistantMarker | ListBullet | QuoteBar => s.fg(p.gray_bright),
        ScrollTrack => s.fg(p.bg_base),
        ScrollThumb => s.fg(p.gray_dim),
        HeadingPrimary => s.fg(p.headings[0]).add_modifier(bold),
        Heading => s.fg(p.headings[1]).add_modifier(bold),
        HeadingTertiary => s.fg(p.headings[2]).add_modifier(bold),
        AlertInfo => s.fg(p.accent_user).add_modifier(bold),
        AlertImportant => s.fg(p.accent_thinking).add_modifier(bold),
        HeadingSubtle => s.fg(p.text_secondary).add_modifier(bold),
        QuoteText => s.fg(p.gray_bright).add_modifier(Modifier::ITALIC),
        Code => s.fg(p.text_secondary).bg(p.bg_dark),
        CodeHeader => s.fg(p.gray_bright).bg(p.bg_dark).add_modifier(bold),
        Strikethrough => s.fg(p.gray).add_modifier(Modifier::CROSSED_OUT),
        // The terminal draws the resting dashed line from the OSC 8 hyperlink.
        // Hover paints a solid underline on top.
        Link => s.fg(p.accent_user),
        Logo | ThinkingGlyph => s.fg(p.accent_brand),
        ModelAccent => s.fg(p.accent_model),
        TaskDone | Success | AlertTip | GoalBadge => s.fg(p.accent_success),
        Warning | AlertWarning => s.fg(p.accent_warning),
        Error | AlertCaution => s.fg(p.accent_error),
        PlanBadge => s.fg(p.accent_plan),
        DiffAdded => s.fg(p.accent_success).bg(p.diff_insert_bg),
        DiffRemoved => s.fg(p.accent_error).bg(p.diff_delete_bg),
        DiffHunk => s.fg(p.accent_brand),
        DiffContext => s,
    }
}
/// 两个 RGB 颜色之间的线性插值（品牌 shimmer 专用，`amount` ∈ 0..=1，
/// 不做钳制——与既有实现逐字节一致；非 RGB 输入返回低端色）。
pub(crate) fn blend(low: Color, high: Color, amount: f64) -> Color {
    if current().is_bandless() {
        return if amount >= 0.5 { high } else { low };
    }
    fn channel(a: u8, b: u8, amount: f64) -> u8 {
        (a as f64 + (b as f64 - a as f64) * amount).round() as u8
    }
    quantize(
        match (color_support::rgb(low), color_support::rgb(high)) {
            (Some((fr, fg, fb)), Some((tr, tg, tb))) => Color::Rgb(
                channel(fr, tr, amount),
                channel(fg, tg, amount),
                channel(fb, tb, amount),
            ),
            _ => low,
        },
        level(),
    )
}

/// Carries a per-item link through span wrapping. The caller extracts this
/// transient style before caching or rendering any terminal cell.
pub(super) fn tag_link_span(style: Style, index: usize) -> Style {
    style.underline_color(Color::Rgb(
        (index >> 16) as u8,
        (index >> 8) as u8,
        index as u8,
    ))
}

pub(super) fn link_span_tag(style: Style) -> Option<usize> {
    match style.underline_color {
        Some(Color::Rgb(r, g, b)) => {
            Some((usize::from(r) << 16) | (usize::from(g) << 8) | usize::from(b))
        }
        _ => None,
    }
}

/// 输入框标题与底边提示随焦点变化。
pub(crate) fn chrome_caption(focused: bool) -> Style {
    let palette = current();
    if palette.is_bandless() {
        return palette.muted();
    }
    let amount = if focused { 0.65 } else { 0.40 };
    Style::default().fg(blend(palette.bg_base, palette.text_secondary, amount))
}

/// syntect 前景进入终端色深的唯一入口。不设置背景。
pub(crate) fn syntax_style(r: u8, g: u8, b: u8, bold: bool, italic: bool) -> Style {
    let mut style = Style::default();
    if bold {
        style = style.add_modifier(Modifier::BOLD);
    }
    if italic {
        style = style.add_modifier(Modifier::ITALIC);
    }
    if level() == ColorLevel::None {
        return style;
    }
    if current().is_bandless() {
        return bandless_syntax(r, g, b, style);
    }
    style.fg(quantize(Color::Rgb(r, g, b), level()))
}

/// SGR 前景进入当前调色板。调用方不写 `Color`。
pub(crate) fn ansi_sgr(bold: bool, fg: Option<u8>) -> Style {
    let palette = current();
    let color = match fg {
        Some(31 | 91) => palette.accent_error,
        Some(32 | 92) => palette.accent_success,
        Some(33 | 93) => palette.accent_warning,
        Some(34 | 94) => palette.accent_plan,
        Some(35 | 95) => palette.accent_thinking,
        Some(36 | 96) => palette.accent_running,
        _ => palette.text_primary,
    };
    let mut style = Style::default().fg(color);
    if bold {
        style = style.add_modifier(Modifier::BOLD);
    }
    style
}

fn bandless_syntax(r: u8, g: u8, b: u8, style: Style) -> Style {
    if r.max(g).max(b) - r.min(g).min(b) < 28 {
        return style.fg(Color::Reset).add_modifier(Modifier::DIM);
    }
    style.fg(ansi16_syntax(r, g, b))
}

fn ansi16_syntax(r: u8, g: u8, b: u8) -> Color {
    let light = detected_mode() == ThemeMode::Light;
    let pick = |dark: Color, bright: Color| if light { dark } else { bright };
    if r > 80 && g > 80 && b < 80 {
        return pick(Color::Yellow, Color::LightYellow);
    }
    if r > 80 && b > 80 && g < 80 {
        return pick(Color::Magenta, Color::LightMagenta);
    }
    if g > 80 && b > 80 && r < 80 {
        return pick(Color::Cyan, Color::LightCyan);
    }
    if r >= g && r >= b {
        return pick(Color::Red, Color::LightRed);
    }
    if g >= b {
        pick(Color::Green, Color::LightGreen)
    } else {
        pick(Color::Blue, Color::LightBlue)
    }
}

/// 解析 `/theme` 或 `CLAT_TUI_THEME` 偏好值。
pub(crate) fn parse_theme_preference(raw: &str) -> Option<ThemePreference> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "auto" | "system" => Some(ThemePreference::Auto),
        "clat-night" | "night" | "dark" | "grok-night" | "groknight" => {
            Some(ThemePreference::Fixed(ThemeMode::Dark))
        }
        "clat-day" | "day" | "light" | "grok-day" | "grokday" => {
            Some(ThemePreference::Fixed(ThemeMode::Light))
        }
        "tokyo-night" | "tokyo" | "tokyonight" => {
            Some(ThemePreference::Fixed(ThemeMode::TokyoNight))
        }
        "rose-pine" | "rosepine" | "rose-pine-moon" => {
            Some(ThemePreference::Fixed(ThemeMode::RosePine))
        }
        "oscura" | "oscura-midnight" => Some(ThemePreference::Fixed(ThemeMode::Oscura)),
        "terminal" | "transparent" | "native" | "terminal-default" => {
            Some(ThemePreference::Fixed(ThemeMode::Terminal))
        }
        _ => None,
    }
}

/// 由背景 RGB 计算相对亮度，区分深浅终端。
pub(crate) fn mode_from_rgb(r: u8, g: u8, b: u8) -> ThemeMode {
    let luma = 0.299 * f64::from(r) + 0.587 * f64::from(g) + 0.114 * f64::from(b);
    if luma > 127.5 {
        ThemeMode::Light
    } else {
        ThemeMode::Dark
    }
}

/// 解析并剥离 OSC 11 响应字节（如 `\x1b]11;rgb:ffff/ffff/ffff\x1b\\` 或 `\x07` 结尾），
/// 同时按原顺序完整保留夹在响应前后的全部非响应字节，避免启动探测吞掉用户输入。
/// Windows 不探测 OSC 11，整组解析只在 Unix 探测路径编译。
#[cfg(unix)]
pub(crate) fn extract_osc11_response(bytes: &[u8]) -> (Option<(u8, u8, u8)>, Vec<u8>) {
    const PREFIX: &[u8] = b"\x1b]11;rgb:";
    let mut search_from = 0usize;
    while let Some(rel) = find_subslice(&bytes[search_from..], PREFIX) {
        let start = search_from + rel;
        let payload_start = start + PREFIX.len();
        let Some((payload_end, term_end)) = find_osc_terminator(bytes, payload_start) else {
            // 终结符尚未到达，等待后续字节而不提前截断。
            return (None, bytes.to_vec());
        };
        if let Some(rgb) = parse_rgb_payload(&bytes[payload_start..payload_end]) {
            let mut leftover = Vec::with_capacity(bytes.len() - (term_end - start));
            leftover.extend_from_slice(&bytes[..start]);
            leftover.extend_from_slice(&bytes[term_end..]);
            return (Some(rgb), leftover);
        }
        search_from = term_end;
    }
    (None, bytes.to_vec())
}

/// 解析 OSC 11 响应字节（如 `\x1b]11;rgb:ffff/ffff/ffff\x1b\\` 或 `\x07` 结尾）。
#[cfg(all(unix, test))]
pub(crate) fn parse_osc11_response(bytes: &[u8]) -> Option<(u8, u8, u8)> {
    extract_osc11_response(bytes).0
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

#[cfg(unix)]
fn find_osc_terminator(bytes: &[u8], from: usize) -> Option<(usize, usize)> {
    let mut i = from;
    while i < bytes.len() {
        if bytes[i] == 0x07 {
            return Some((i, i + 1));
        }
        if bytes[i] == 0x1b && i + 1 < bytes.len() && bytes[i + 1] == b'\\' {
            return Some((i, i + 2));
        }
        i += 1;
    }
    None
}

#[cfg(unix)]
fn parse_rgb_payload(payload: &[u8]) -> Option<(u8, u8, u8)> {
    let text = std::str::from_utf8(payload).ok()?;
    let mut parts = text.split('/');
    let r = parse_hex_channel(parts.next()?)?;
    let g = parse_hex_channel(parts.next()?)?;
    let b = parse_hex_channel(parts.next()?)?;
    if parts.next().is_some() {
        return None;
    }
    Some((r, g, b))
}

#[cfg(unix)]
fn parse_hex_channel(hex: &str) -> Option<u8> {
    if hex.is_empty() || hex.len() > 4 {
        return None;
    }
    let value = u32::from_str_radix(hex, 16).ok()?;
    let max = (1u32 << (hex.len() * 4)) - 1;
    Some(((value * 255 + max / 2) / max) as u8)
}

/// 解析 `COLORFGBG`（格式 `fg;bg` 或 `fg;default;bg`），按末段背景索引判断明暗。
pub(crate) fn mode_from_colorfgbg(raw: &str) -> Option<ThemeMode> {
    let bg = raw.rsplit(';').next()?.trim().parse::<u8>().ok()?;
    match bg {
        7 | 15 => Some(ThemeMode::Light),
        0..=6 | 8 => Some(ThemeMode::Dark),
        _ => None,
    }
}

/// 优先级：显式 `CLAT_TUI_THEME` > OSC 11 探测 > `COLORFGBG` > 默认 Dark。
pub(crate) fn resolve_theme_mode(
    env_override: Option<&str>,
    probed_rgb: Option<(u8, u8, u8)>,
    colorfgbg: Option<&str>,
) -> ThemeMode {
    match env_override.and_then(parse_theme_preference) {
        Some(ThemePreference::Fixed(kind)) => return kind,
        Some(ThemePreference::Auto) | None => {}
    }
    if let Some((r, g, b)) = probed_rgb {
        return mode_from_rgb(r, g, b);
    }
    if let Some(mode) = colorfgbg.and_then(mode_from_colorfgbg) {
        return mode;
    }
    ThemeMode::Dark
}

/// Auto prefers the system appearance and only probes OSC 11 if it is unknown.
/// Replay any ordinary input read during the bounded probe.
pub(crate) fn detect_terminal_background(preference: ThemePreference) -> Vec<u8> {
    if let ThemePreference::Fixed(mode) = preference
        && mode.supported()
    {
        let mode = appearance::system_mode().or_else(|| {
            std::env::var("COLORFGBG")
                .ok()
                .as_deref()
                .and_then(mode_from_colorfgbg)
        });
        if let Some(mode) = mode {
            set_detected_mode(mode);
        }
        return Vec::new();
    }
    if let Some(mode) = appearance::system_mode() {
        set_detected_mode(mode);
        return Vec::new();
    }
    let colorfgbg = std::env::var("COLORFGBG").ok();
    let (probed, leftover) = if std::io::stdin().is_terminal() && std::io::stdout().is_terminal() {
        probe_osc11_background(std::time::Duration::from_millis(80))
    } else {
        (None, Vec::new())
    };
    let detected = resolve_theme_mode(None, probed, colorfgbg.as_deref());
    set_detected_mode(detected);
    leftover
}

#[cfg(unix)]
fn probe_osc11_background(timeout: std::time::Duration) -> (Option<(u8, u8, u8)>, Vec<u8>) {
    use std::os::fd::AsRawFd;
    let fd = std::io::stdin().as_raw_fd();
    let mut out = std::io::stdout();
    probe_osc11_on_fds(fd, &mut out, timeout)
}

/// 在指定读写端执行限时 OSC 11 探测；收到合法颜色响应时立即剥离该响应并返回
/// 夹在前后（或超时前）的全部原始输入字节，确保不吞掉启动前夕的用户按键。
#[cfg(unix)]
pub(crate) fn probe_osc11_on_fds(
    in_fd: libc::c_int,
    out: &mut dyn std::io::Write,
    timeout: std::time::Duration,
) -> (Option<(u8, u8, u8)>, Vec<u8>) {
    use std::time::Instant;

    if out.write_all(b"\x1b]11;?\x1b\\").is_err() || out.flush().is_err() {
        return (None, Vec::new());
    }
    let deadline = Instant::now() + timeout;
    let mut buf = Vec::with_capacity(64);
    while buf.len() < 256 {
        let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
            break;
        };
        let mut pfd = libc::pollfd {
            fd: in_fd,
            events: libc::POLLIN,
            revents: 0,
        };
        let ms = remaining.as_millis().min(i32::MAX as u128) as i32;
        // SAFETY: `pfd` 指向有效的栈上 pollfd 结构，nfds=1。
        let ready = unsafe { libc::poll(&mut pfd, 1, ms) };
        if ready <= 0 || (pfd.revents & libc::POLLIN) == 0 {
            break;
        }
        let mut byte = [0u8; 1];
        // SAFETY: `in_fd` 为有效可读文件描述符，读取 1 字节到栈缓冲。
        let read = unsafe { libc::read(in_fd, byte.as_mut_ptr().cast(), 1) };
        if read <= 0 {
            break;
        }
        buf.push(byte[0]);
        let (rgb, leftover) = extract_osc11_response(&buf);
        if rgb.is_some() {
            return (rgb, leftover);
        }
    }
    extract_osc11_response(&buf)
}

#[cfg(not(unix))]
fn probe_osc11_background(_timeout: std::time::Duration) -> (Option<(u8, u8, u8)>, Vec<u8>) {
    (None, Vec::new())
}

/// 将启动期 OSC 11 探测保留下来的原始输入字节按原顺序解码为终端事件，
/// 以便在主事件线程启动之前优先排入事件队列。
pub(crate) fn decode_startup_input_events(bytes: &[u8]) -> Vec<crossterm::event::Event> {
    use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};
    let mut events = Vec::new();
    let mut i = 0usize;
    while i < bytes.len() {
        let b = bytes[i];
        if b == 0x1b {
            let (ev, consumed) = decode_escape_event(&bytes[i..]);
            events.push(ev);
            i += consumed;
        } else if b == b'\r' || b == b'\n' {
            events.push(Event::Key(KeyEvent::new(
                KeyCode::Enter,
                KeyModifiers::NONE,
            )));
            i += 1;
        } else if b == b'\t' {
            events.push(Event::Key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE)));
            i += 1;
        } else if b == 0x7f || b == 0x08 {
            events.push(Event::Key(KeyEvent::new(
                KeyCode::Backspace,
                KeyModifiers::NONE,
            )));
            i += 1;
        } else if (0x01..=0x1a).contains(&b) {
            let ch = (b'a' + (b - 1)) as char;
            events.push(Event::Key(KeyEvent::new(
                KeyCode::Char(ch),
                KeyModifiers::CONTROL,
            )));
            i += 1;
        } else if b.is_ascii() {
            events.push(Event::Key(KeyEvent::new(
                KeyCode::Char(b as char),
                KeyModifiers::NONE,
            )));
            i += 1;
        } else if let Some((ch, len)) = decode_utf8_char(&bytes[i..]) {
            events.push(Event::Key(KeyEvent::new(
                KeyCode::Char(ch),
                KeyModifiers::NONE,
            )));
            i += len;
        } else {
            i += 1;
        }
    }
    events
}

fn decode_escape_event(slice: &[u8]) -> (crossterm::event::Event, usize) {
    use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};
    if slice.starts_with(b"\x1b[200~")
        && let Some(end) = find_subslice(&slice[6..], b"\x1b[201~")
    {
        let text = String::from_utf8_lossy(&slice[6..6 + end]).into_owned();
        return (Event::Paste(text), 6 + end + 6);
    }
    if slice.len() >= 3 && slice[1] == b'[' {
        let code = match slice[2] {
            b'A' => Some((KeyCode::Up, 3)),
            b'B' => Some((KeyCode::Down, 3)),
            b'C' => Some((KeyCode::Right, 3)),
            b'D' => Some((KeyCode::Left, 3)),
            b'H' => Some((KeyCode::Home, 3)),
            b'F' => Some((KeyCode::End, 3)),
            b'3' if slice.get(3) == Some(&b'~') => Some((KeyCode::Delete, 4)),
            _ => None,
        };
        if let Some((key, len)) = code {
            return (Event::Key(KeyEvent::new(key, KeyModifiers::NONE)), len);
        }
    }
    if let Some(&next) = slice.get(1)
        && next.is_ascii_graphic()
    {
        return (
            Event::Key(KeyEvent::new(
                KeyCode::Char(next as char),
                KeyModifiers::ALT,
            )),
            2,
        );
    }
    (
        Event::Key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)),
        1,
    )
}

fn decode_utf8_char(slice: &[u8]) -> Option<(char, usize)> {
    match std::str::from_utf8(slice) {
        Ok(valid) => valid.chars().next().map(|ch| (ch, ch.len_utf8())),
        Err(err) if err.valid_up_to() > 0 => std::str::from_utf8(&slice[..err.valid_up_to()])
            .ok()?
            .chars()
            .next()
            .map(|ch| (ch, ch.len_utf8())),
        Err(_) => None,
    }
}

/// 终端升级下载进度条使用的主题色配置（复用 CLAT 当前主题 `accent_brand`）。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct UpgradeBarTheme {
    /// 已下载部分（`━`/`╸`）的前景 ANSI SGR 序列；无色终端为空串。
    pub fill_ansi: String,
    /// 未下载轨道（`─`）的前景 ANSI SGR 序列；无色终端为空串。
    pub track_ansi: String,
    /// 是否使用 Unicode 细线字符（`━╸─`），老旧控制台或 `TERM=dumb` 回退 ASCII。
    pub unicode: bool,
}

/// 读取当前 CLAT 主题的升级进度条配色。
/// 若由 TUI 按 `Ctrl+U` 退出衔接升级，直接复用 TUI 已激活的调色板；
/// 若直接运行 `clat upgrade`，则按持久化主题偏好与系统明暗解析，不触发 OSC 11 探测。
pub fn upgrade_bar_theme() -> UpgradeBarTheme {
    let palette = if INITIALIZED.get() {
        current()
    } else {
        resolve_cli_palette()
    };
    let dumb = std::env::var("TERM")
        .map(|term| term.eq_ignore_ascii_case("dumb"))
        .unwrap_or(false);
    let unicode = !crate::tui::glyphs::legacy() && !dumb;
    upgrade_bar_theme_for_palette(palette, unicode)
}

fn resolve_cli_palette() -> Palette {
    let prefs = appearance::Appearance::load(None);
    let detected = appearance::system_mode()
        .or_else(|| {
            std::env::var("COLORFGBG")
                .ok()
                .as_deref()
                .and_then(mode_from_colorfgbg)
        })
        .unwrap_or(ThemeMode::Dark);
    let mode = match prefs.preference {
        ThemePreference::Fixed(kind) if kind.supported() => kind,
        _ if detected == ThemeMode::Light => prefs.light,
        _ => prefs.dark,
    };
    Palette::new(mode, level())
}

fn upgrade_bar_theme_for_palette(palette: Palette, unicode: bool) -> UpgradeBarTheme {
    UpgradeBarTheme {
        fill_ansi: color_to_fg_ansi(palette.accent_brand),
        track_ansi: color_to_fg_ansi(palette.gray_dim),
        unicode,
    }
}

fn color_to_fg_ansi(color: Color) -> String {
    match color {
        Color::Rgb(r, g, b) => format!("\x1b[38;2;{r};{g};{b}m"),
        Color::Indexed(index) => format!("\x1b[38;5;{index}m"),
        Color::Black => "\x1b[30m".into(),
        Color::Red => "\x1b[31m".into(),
        Color::Green => "\x1b[32m".into(),
        Color::Yellow => "\x1b[33m".into(),
        Color::Blue => "\x1b[34m".into(),
        Color::Magenta => "\x1b[35m".into(),
        Color::Cyan => "\x1b[36m".into(),
        Color::Gray => "\x1b[37m".into(),
        Color::DarkGray => "\x1b[90m".into(),
        Color::LightRed => "\x1b[91m".into(),
        Color::LightGreen => "\x1b[92m".into(),
        Color::LightYellow => "\x1b[93m".into(),
        Color::LightBlue => "\x1b[94m".into(),
        Color::LightMagenta => "\x1b[95m".into(),
        Color::LightCyan => "\x1b[96m".into(),
        Color::White => "\x1b[97m".into(),
        Color::Reset => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blend_interpolates_between_the_brand_endpoints() {
        assert_eq!(
            blend(current().accent_brand, current().accent_brand_high, 0.0),
            current().accent_brand
        );
        assert_eq!(
            blend(current().accent_brand, current().accent_brand_high, 1.0),
            current().accent_brand_high
        );
        let Color::Rgb(r, g, b) = blend(current().accent_brand, current().accent_brand_high, 0.5)
        else {
            panic!("blend must stay RGB");
        };
        assert!(
            (65..=211).contains(&r) && (118..=226).contains(&g) && (226..=255).contains(&b),
            "midpoint between the endpoints: {r},{g},{b}"
        );
        // 非 RGB 退化输入返回低端色。
        assert_eq!(blend(Color::Reset, Color::Red, 0.5), Color::Reset);
    }

    #[cfg(unix)]
    #[test]
    fn parses_osc11_responses_across_bit_depths_and_terminators() {
        assert_eq!(
            parse_osc11_response(b"\x1b]11;rgb:ffff/ffff/ffff\x1b\\"),
            Some((255, 255, 255))
        );
        assert_eq!(
            parse_osc11_response(b"\x1b]11;rgb:1e1e/1e1e/2e2e\x07"),
            Some((0x1e, 0x1e, 0x2e))
        );
        assert_eq!(
            parse_osc11_response(b"noise\x1b]11;rgb:ff/80/00\x07"),
            Some((0xff, 0x80, 0x00))
        );
        assert_eq!(
            parse_osc11_response(b"\x1b]11;rgb:fff/000/888\x1b\\"),
            Some((255, 0, 136))
        );
        assert_eq!(
            parse_osc11_response(b"\x1b]11;rgb:zzzz/0000/0000\x07"),
            None
        );
        assert_eq!(parse_osc11_response(b"not an osc sequence"), None);
    }

    #[test]
    fn resolves_theme_mode_with_expected_precedence() {
        assert_eq!(mode_from_rgb(250, 250, 250), ThemeMode::Light);
        assert_eq!(mode_from_rgb(24, 24, 30), ThemeMode::Dark);
        assert_eq!(mode_from_colorfgbg("0;15"), Some(ThemeMode::Light));
        assert_eq!(mode_from_colorfgbg("15;default;0"), Some(ThemeMode::Dark));
        assert_eq!(mode_from_colorfgbg("invalid"), None);

        // 显式环境覆盖高于探测值与 COLORFGBG。
        assert_eq!(
            resolve_theme_mode(Some("dark"), Some((255, 255, 255)), Some("0;15")),
            ThemeMode::Dark
        );
        assert_eq!(
            resolve_theme_mode(Some("light"), Some((0, 0, 0)), Some("15;0")),
            ThemeMode::Light
        );
        // auto 优先用 OSC 11，再回退 COLORFGBG，再默认 Dark。
        assert_eq!(
            resolve_theme_mode(Some("auto"), Some((245, 245, 245)), Some("15;0")),
            ThemeMode::Light
        );
        assert_eq!(
            resolve_theme_mode(None, None, Some("0;15")),
            ThemeMode::Light
        );
        assert_eq!(resolve_theme_mode(None, None, None), ThemeMode::Dark);
    }

    #[test]
    fn light_mode_avoids_dark_slab_backgrounds_and_white_text() {
        assert_ne!(
            style_for(Role::UserBlock, ThemeMode::Light).bg,
            style_for(Role::UserBlock, ThemeMode::Dark).bg
        );
        assert_ne!(
            style_for(Role::Code, ThemeMode::Light).bg,
            style_for(Role::Code, ThemeMode::Dark).bg
        );
        assert_ne!(
            style_for(Role::HeadingTertiary, ThemeMode::Light).fg,
            Some(Color::White)
        );
        assert_ne!(
            style_for(Role::DiffAdded, ThemeMode::Light).bg,
            style_for(Role::DiffAdded, ThemeMode::Dark).bg
        );
        assert_ne!(
            style_for(Role::DiffRemoved, ThemeMode::Light).bg,
            style_for(Role::DiffRemoved, ThemeMode::Dark).bg
        );
    }

    #[cfg(unix)]
    #[test]
    fn probe_osc11_on_pty_identifies_light_theme_and_preserves_interleaved_input_order() {
        use crossterm::event::{Event, KeyCode};

        let mut master: libc::c_int = -1;
        let mut slave: libc::c_int = -1;
        // SAFETY: openpty 接收栈上输出指针，其余为 null。
        assert_eq!(
            unsafe {
                libc::openpty(
                    &mut master,
                    &mut slave,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                )
            },
            0,
            "openpty must succeed"
        );
        // 将 slave 设为 raw mode，模拟 TUI 启动时已进入 raw mode 的真实终端。
        // SAFETY: slave 为有效 TTY fd。
        unsafe {
            let mut termios = std::mem::zeroed::<libc::termios>();
            assert_eq!(libc::tcgetattr(slave, &mut termios), 0);
            libc::cfmakeraw(&mut termios);
            assert_eq!(libc::tcsetattr(slave, libc::TCSANOW, &termios), 0);
        }

        // 在合法 OSC 11 响应之前发送 "abc"，复现启动前夕的提前按键。
        let pre = b"abc\x1b]11;rgb:ffff/ffff/ffff\x1b\\";
        // SAFETY: master 为有效 PTY 主端 fd。
        assert_eq!(
            unsafe { libc::write(master, pre.as_ptr().cast(), pre.len()) },
            pre.len() as isize
        );

        let mut query_written = Vec::new();
        let (rgb, leftover) = probe_osc11_on_fds(
            slave,
            &mut query_written,
            std::time::Duration::from_millis(200),
        );
        assert_eq!(query_written, b"\x1b]11;?\x1b\\");
        assert_eq!(rgb, Some((255, 255, 255)));
        assert_eq!(mode_from_rgb(255, 255, 255), ThemeMode::Light);
        assert_eq!(
            leftover, b"abc",
            "OSC 11 probe must preserve preceding user input verbatim"
        );

        // 探测结束后再发送 "z"，验证探测前保留字节与后续输入合并后保持严格原序。
        let post = b"z";
        // SAFETY: master 为有效 PTY 主端 fd。
        assert_eq!(
            unsafe { libc::write(master, post.as_ptr().cast(), post.len()) },
            1
        );
        let mut tail = [0u8; 1];
        let mut pfd = libc::pollfd {
            fd: slave,
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: pfd 与 slave 有效。
        assert!(unsafe { libc::poll(&mut pfd, 1, 200) } > 0);
        assert_eq!(unsafe { libc::read(slave, tail.as_mut_ptr().cast(), 1) }, 1);
        // SAFETY: 释放测试 PTY 文件描述符。
        unsafe {
            libc::close(slave);
            libc::close(master);
        }

        let mut combined_chars = Vec::new();
        for ev in decode_startup_input_events(&leftover)
            .into_iter()
            .chain(decode_startup_input_events(&tail))
        {
            if let Event::Key(key) = ev
                && let KeyCode::Char(ch) = key.code
            {
                combined_chars.push(ch);
            }
        }
        assert_eq!(combined_chars, vec!['a', 'b', 'c', 'z']);
    }

    #[test]
    fn decode_startup_input_events_preserves_utf8_control_and_csi_order() {
        use crossterm::event::{Event, KeyCode, KeyModifiers};
        let events = decode_startup_input_events(b"\xe4\xbd\xa0\x1b[A\r\x1b[200~hi\x1b[201~");
        assert_eq!(events.len(), 4);
        assert!(matches!(
            events[0],
            Event::Key(k) if k.code == KeyCode::Char('你') && k.modifiers == KeyModifiers::NONE
        ));
        assert!(matches!(events[1], Event::Key(k) if k.code == KeyCode::Up));
        assert!(matches!(events[2], Event::Key(k) if k.code == KeyCode::Enter));
        assert!(matches!(&events[3], Event::Paste(p) if p == "hi"));
    }

    #[test]
    fn upgrade_bar_theme_maps_brand_and_track_colors_across_themes_and_levels() {
        let dark = upgrade_bar_theme_for_palette(
            Palette::new(ThemeMode::Dark, ColorLevel::TrueColor),
            true,
        );
        assert_eq!(dark.fill_ansi, "\x1b[38;2;91;141;240m");
        assert_eq!(dark.track_ansi, "\x1b[38;2;88;88;88m");
        assert!(dark.unicode);

        let rose = upgrade_bar_theme_for_palette(
            Palette::new(ThemeMode::RosePine, ColorLevel::TrueColor),
            true,
        );
        assert_eq!(rose.fill_ansi, "\x1b[38;2;196;167;231m");

        let indexed = upgrade_bar_theme_for_palette(
            Palette::new(ThemeMode::Light, ColorLevel::Ansi256),
            true,
        );
        assert!(indexed.fill_ansi.starts_with("\x1b[38;5;"));
        assert!(indexed.track_ansi.starts_with("\x1b[38;5;"));

        let terminal = upgrade_bar_theme_for_palette(
            Palette::new(ThemeMode::Terminal, ColorLevel::TrueColor),
            true,
        );
        assert_eq!(terminal.fill_ansi, "\x1b[34m");
        assert_eq!(terminal.track_ansi, "\x1b[90m");

        let plain =
            upgrade_bar_theme_for_palette(Palette::new(ThemeMode::Dark, ColorLevel::None), false);
        assert!(plain.fill_ansi.is_empty());
        assert!(plain.track_ansi.is_empty());
        assert!(!plain.unicode);
    }
}

#[cfg(test)]
mod upgrade_tests;
