//! 样式角色表（phase-1 P0-2 + TUI-OC-05 明暗自适应）：前端全部视觉样式的单一事实来源。
//!
//! 组件不直接构造 `Color`/`Style`——除本文件外，前端生产代码不出现
//! `Color::`（`tests/architecture_boundaries.rs` 的门禁强制）。一义一
//! 角色；运行期支持 Dark / Light 两套配色（默认 Dark，真 TTY 启动时经
//! OSC 11 / `COLORFGBG` 自动探测，并支持 `CLAT_TUI_THEME` 与 `/theme` 覆盖）。
//!
//! 真彩白名单（16 色 + 前景纪律的显式例外，新增必须在此登记并说明）：
//! - 品牌思考动画 shimmer 的两个端点（运行时在两端之间插值）；
//! - 静态 ASCII LOGO 复用 shimmer 低端色值（见 `Role::Logo`，不新增色）；
//! - 用户消息块、代码块、Diff 行与工作流徽标在暗/亮背景下的可读性底色与前景色。

use ratatui::style::{Color, Modifier, Style};
use std::io::IsTerminal;
#[cfg(not(test))]
use std::sync::atomic::{AtomicU8, Ordering};

/// 终端主题明暗模式。
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum ThemeMode {
    #[default]
    Dark,
    Light,
}

/// 用户的主题偏好（环境变量或 `/theme` 参数）。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ThemePreference {
    Auto,
    Dark,
    Light,
}

impl ThemeMode {
    #[cfg(not(test))]
    fn as_u8(self) -> u8 {
        match self {
            Self::Dark => 0,
            Self::Light => 1,
        }
    }

    #[cfg(not(test))]
    fn from_u8(value: u8) -> Self {
        if value == 1 { Self::Light } else { Self::Dark }
    }

    pub(crate) fn label_key(self) -> &'static str {
        match self {
            Self::Dark => "tui.theme_dark",
            Self::Light => "tui.theme_light",
        }
    }
}

#[cfg(not(test))]
static ACTIVE_MODE: AtomicU8 = AtomicU8::new(0);
#[cfg(not(test))]
static DETECTED_MODE: AtomicU8 = AtomicU8::new(0);

#[cfg(test)]
thread_local! {
    static TEST_ACTIVE_MODE: std::cell::Cell<ThemeMode> = const { std::cell::Cell::new(ThemeMode::Dark) };
    static TEST_DETECTED_MODE: std::cell::Cell<ThemeMode> = const { std::cell::Cell::new(ThemeMode::Dark) };
}

pub(crate) fn current_mode() -> ThemeMode {
    #[cfg(test)]
    {
        TEST_ACTIVE_MODE.with(std::cell::Cell::get)
    }
    #[cfg(not(test))]
    {
        ThemeMode::from_u8(ACTIVE_MODE.load(Ordering::Relaxed))
    }
}

pub(crate) fn set_mode(mode: ThemeMode) {
    #[cfg(test)]
    {
        TEST_ACTIVE_MODE.with(|cell| cell.set(mode));
    }
    #[cfg(not(test))]
    {
        ACTIVE_MODE.store(mode.as_u8(), Ordering::Relaxed);
    }
}

pub(crate) fn detected_mode() -> ThemeMode {
    #[cfg(test)]
    {
        TEST_DETECTED_MODE.with(std::cell::Cell::get)
    }
    #[cfg(not(test))]
    {
        ThemeMode::from_u8(DETECTED_MODE.load(Ordering::Relaxed))
    }
}

pub(crate) fn set_detected_mode(mode: ThemeMode) {
    #[cfg(test)]
    {
        TEST_DETECTED_MODE.with(|cell| cell.set(mode));
    }
    #[cfg(not(test))]
    {
        DETECTED_MODE.store(mode.as_u8(), Ordering::Relaxed);
    }
}

/// 品牌 shimmer 低端（白名单成员）。
pub(crate) const BRAND_SHIMMER_LOW: Color = Color::Rgb(65, 118, 230);
/// 品牌 shimmer 高端（白名单成员）。
pub(crate) const BRAND_SHIMMER_HIGH: Color = Color::Rgb(211, 226, 255);

// 暗色模式真彩白名单
const DARK_USER_BG: Color = Color::Rgb(48, 50, 60);
const DARK_USER_FG: Color = Color::Rgb(233, 234, 239);
const DARK_CODE_BG: Color = Color::Rgb(36, 39, 46);
const DARK_CODE_FG: Color = Color::Rgb(185, 214, 232);
const DARK_DIFF_ADD_BG: Color = Color::Rgb(24, 52, 34);
const DARK_DIFF_ADD_FG: Color = Color::Rgb(140, 228, 165);
const DARK_DIFF_DEL_BG: Color = Color::Rgb(62, 26, 30);
const DARK_DIFF_DEL_FG: Color = Color::Rgb(245, 152, 160);
const DARK_GOAL_FG: Color = Color::Rgb(92, 240, 125);
const DARK_PLAN_FG: Color = Color::Rgb(240, 189, 90);

// 浅色模式真彩白名单
const LIGHT_USER_BG: Color = Color::Rgb(232, 236, 244);
const LIGHT_USER_FG: Color = Color::Rgb(28, 33, 43);
const LIGHT_USER_MARKER_FG: Color = Color::Rgb(176, 102, 0);
const LIGHT_CODE_BG: Color = Color::Rgb(238, 241, 246);
const LIGHT_CODE_FG: Color = Color::Rgb(30, 58, 95);
const LIGHT_CODE_HEADER_FG: Color = Color::Rgb(95, 107, 122);
const LIGHT_HEADING_PRIMARY_FG: Color = Color::Rgb(15, 92, 138);
const LIGHT_HEADING_TERTIARY_FG: Color = Color::Rgb(32, 38, 48);
const LIGHT_MUTED_FG: Color = Color::Rgb(92, 102, 116);
const LIGHT_LINK_FG: Color = Color::Rgb(22, 92, 184);
const LIGHT_DIFF_ADD_BG: Color = Color::Rgb(224, 246, 230);
const LIGHT_DIFF_ADD_FG: Color = Color::Rgb(20, 108, 46);
const LIGHT_DIFF_DEL_BG: Color = Color::Rgb(253, 232, 234);
const LIGHT_DIFF_DEL_FG: Color = Color::Rgb(168, 30, 42);
const LIGHT_GOAL_FG: Color = Color::Rgb(20, 122, 54);
const LIGHT_PLAN_FG: Color = Color::Rgb(168, 104, 0);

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
    /// 静态 ASCII LOGO（欢迎页 + 退出告别）。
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
    style_for(role, current_mode())
}

pub(crate) fn style_for(role: Role, mode: ThemeMode) -> Style {
    match mode {
        ThemeMode::Dark => dark_style(role),
        ThemeMode::Light => light_style(role),
    }
}

fn dark_style(role: Role) -> Style {
    match role {
        Role::UserBlock => Style::default().fg(DARK_USER_FG).bg(DARK_USER_BG),
        Role::UserMarker => Style::default()
            .fg(Color::Yellow)
            .bg(DARK_USER_BG)
            .add_modifier(Modifier::BOLD),
        Role::AssistantMarker => Style::default().fg(Color::Gray),
        Role::HeadingPrimary => Style::default()
            .fg(Color::LightCyan)
            .add_modifier(Modifier::BOLD),
        Role::HeadingTertiary => Style::default()
            .fg(Color::White)
            .add_modifier(Modifier::BOLD),
        Role::HeadingSubtle => Style::default()
            .fg(Color::Gray)
            .add_modifier(Modifier::BOLD),
        Role::QuoteText => Style::default()
            .fg(Color::Gray)
            .add_modifier(Modifier::ITALIC),
        Role::Code => Style::default().fg(DARK_CODE_FG).bg(DARK_CODE_BG),
        Role::CodeHeader => Style::default()
            .fg(Color::DarkGray)
            .bg(DARK_CODE_BG)
            .add_modifier(Modifier::BOLD),
        Role::Link => Style::default()
            .fg(Color::LightBlue)
            .add_modifier(Modifier::UNDERLINED),
        Role::DiffAdded => Style::default().fg(DARK_DIFF_ADD_FG).bg(DARK_DIFF_ADD_BG),
        Role::DiffRemoved => Style::default().fg(DARK_DIFF_DEL_FG).bg(DARK_DIFF_DEL_BG),
        Role::DiffHunk => Style::default()
            .fg(Color::Cyan)
            .add_modifier(Modifier::BOLD),
        Role::DiffGutter => Style::default().fg(Color::DarkGray),
        Role::DiffContext => Style::default(),
        Role::GoalBadge => Style::default().fg(DARK_GOAL_FG),
        Role::PlanBadge => Style::default().fg(DARK_PLAN_FG),
        other => shared_style(other),
    }
}

fn light_style(role: Role) -> Style {
    match role {
        Role::Faint | Role::ScrollTrack | Role::TaskTodo | Role::Frontmatter => {
            Style::default().fg(LIGHT_MUTED_FG)
        }
        Role::UserBlock => Style::default().fg(LIGHT_USER_FG).bg(LIGHT_USER_BG),
        Role::UserMarker => Style::default()
            .fg(LIGHT_USER_MARKER_FG)
            .bg(LIGHT_USER_BG)
            .add_modifier(Modifier::BOLD),
        Role::AssistantMarker => Style::default().fg(LIGHT_MUTED_FG),
        Role::HeadingPrimary => Style::default()
            .fg(LIGHT_HEADING_PRIMARY_FG)
            .add_modifier(Modifier::BOLD),
        Role::HeadingTertiary => Style::default()
            .fg(LIGHT_HEADING_TERTIARY_FG)
            .add_modifier(Modifier::BOLD),
        Role::HeadingSubtle => Style::default()
            .fg(LIGHT_MUTED_FG)
            .add_modifier(Modifier::BOLD),
        Role::QuoteText => Style::default()
            .fg(LIGHT_MUTED_FG)
            .add_modifier(Modifier::ITALIC),
        Role::Code => Style::default().fg(LIGHT_CODE_FG).bg(LIGHT_CODE_BG),
        Role::CodeHeader => Style::default()
            .fg(LIGHT_CODE_HEADER_FG)
            .bg(LIGHT_CODE_BG)
            .add_modifier(Modifier::BOLD),
        Role::Strikethrough => Style::default()
            .fg(LIGHT_MUTED_FG)
            .add_modifier(Modifier::CROSSED_OUT),
        Role::Link => Style::default()
            .fg(LIGHT_LINK_FG)
            .add_modifier(Modifier::UNDERLINED),
        Role::DiffAdded => Style::default().fg(LIGHT_DIFF_ADD_FG).bg(LIGHT_DIFF_ADD_BG),
        Role::DiffRemoved => Style::default().fg(LIGHT_DIFF_DEL_FG).bg(LIGHT_DIFF_DEL_BG),
        Role::DiffHunk => Style::default()
            .fg(LIGHT_HEADING_PRIMARY_FG)
            .add_modifier(Modifier::BOLD),
        Role::DiffGutter => Style::default().fg(LIGHT_MUTED_FG),
        Role::DiffContext => Style::default(),
        Role::GoalBadge => Style::default().fg(LIGHT_GOAL_FG),
        Role::PlanBadge => Style::default().fg(LIGHT_PLAN_FG),
        other => shared_style(other),
    }
}

fn shared_style(role: Role) -> Style {
    match role {
        Role::Bold => Style::default().add_modifier(Modifier::BOLD),
        Role::Italic => Style::default().add_modifier(Modifier::ITALIC),
        Role::Dim => Style::default().add_modifier(Modifier::DIM),
        Role::Faint | Role::ScrollTrack | Role::TaskTodo | Role::Frontmatter => {
            Style::default().fg(Color::DarkGray)
        }
        Role::Selected => Style::default().add_modifier(Modifier::REVERSED),
        Role::ScrollThumb | Role::ListBullet | Role::QuoteBar | Role::ModelAccent => {
            Style::default().fg(Color::Cyan)
        }
        Role::Heading | Role::AlertInfo => Style::default()
            .fg(Color::Cyan)
            .add_modifier(Modifier::BOLD),
        Role::Strikethrough => Style::default()
            .fg(Color::DarkGray)
            .add_modifier(Modifier::CROSSED_OUT),
        Role::TaskDone | Role::Success => Style::default().fg(Color::Green),
        Role::AlertTip => Style::default()
            .fg(Color::Green)
            .add_modifier(Modifier::BOLD),
        Role::AlertImportant => Style::default()
            .fg(Color::Magenta)
            .add_modifier(Modifier::BOLD),
        Role::AlertWarning => Style::default()
            .fg(Color::Yellow)
            .add_modifier(Modifier::BOLD),
        Role::AlertCaution => Style::default().fg(Color::Red).add_modifier(Modifier::BOLD),
        Role::ThinkingGlyph | Role::Logo => Style::default().fg(BRAND_SHIMMER_LOW),
        Role::Warning => Style::default().fg(Color::Yellow),
        Role::Error => Style::default().fg(Color::Red),
        _ => Style::default(),
    }
}

/// 两个 RGB 颜色之间的线性插值（品牌 shimmer 专用，`amount` ∈ 0..=1，
/// 不做钳制——与既有实现逐字节一致；非 RGB 输入返回低端色）。
pub(crate) fn blend(low: Color, high: Color, amount: f64) -> Color {
    fn channel(a: u8, b: u8, amount: f64) -> u8 {
        (a as f64 + (b as f64 - a as f64) * amount).round() as u8
    }
    match (low, high) {
        (Color::Rgb(fr, fg, fb), Color::Rgb(tr, tg, tb)) => Color::Rgb(
            channel(fr, tr, amount),
            channel(fg, tg, amount),
            channel(fb, tb, amount),
        ),
        _ => low,
    }
}

/// 解析 `/theme` 或 `CLAT_TUI_THEME` 偏好值。
pub(crate) fn parse_theme_preference(raw: &str) -> Option<ThemePreference> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "auto" | "system" => Some(ThemePreference::Auto),
        "dark" => Some(ThemePreference::Dark),
        "light" => Some(ThemePreference::Light),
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
#[cfg(test)]
pub(crate) fn parse_osc11_response(bytes: &[u8]) -> Option<(u8, u8, u8)> {
    extract_osc11_response(bytes).0
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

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
        Some(ThemePreference::Dark) => return ThemeMode::Dark,
        Some(ThemePreference::Light) => return ThemeMode::Light,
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

/// 在已切入 raw mode 且尚未启动输入读取线程前探测并应用终端主题，
/// 返回生效主题模式及探测窗口内已从 stdin 读入的非响应用户输入字节。
pub(crate) fn detect_and_apply_terminal_theme() -> (ThemeMode, Vec<u8>) {
    let env_override = std::env::var("CLAT_TUI_THEME").ok();
    let colorfgbg = std::env::var("COLORFGBG").ok();
    let needs_probe = !matches!(
        env_override.as_deref().and_then(parse_theme_preference),
        Some(ThemePreference::Dark | ThemePreference::Light)
    );
    let (probed, leftover) =
        if needs_probe && std::io::stdin().is_terminal() && std::io::stdout().is_terminal() {
            probe_osc11_background(std::time::Duration::from_millis(80))
        } else {
            (None, Vec::new())
        };
    let detected = resolve_theme_mode(None, probed, colorfgbg.as_deref());
    let active = resolve_theme_mode(env_override.as_deref(), probed, colorfgbg.as_deref());
    set_detected_mode(detected);
    set_mode(active);
    (active, leftover)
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blend_interpolates_between_the_brand_endpoints() {
        assert_eq!(
            blend(BRAND_SHIMMER_LOW, BRAND_SHIMMER_HIGH, 0.0),
            BRAND_SHIMMER_LOW
        );
        assert_eq!(
            blend(BRAND_SHIMMER_LOW, BRAND_SHIMMER_HIGH, 1.0),
            BRAND_SHIMMER_HIGH
        );
        let Color::Rgb(r, g, b) = blend(BRAND_SHIMMER_LOW, BRAND_SHIMMER_HIGH, 0.5) else {
            panic!("blend must stay RGB");
        };
        assert!(
            (65..=211).contains(&r) && (118..=226).contains(&g) && (230..=255).contains(&b),
            "midpoint between the endpoints: {r},{g},{b}"
        );
        // 非 RGB 退化输入返回低端色。
        assert_eq!(blend(Color::Cyan, Color::Red, 0.5), Color::Cyan);
    }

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
}
