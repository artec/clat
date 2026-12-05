//! CLAT ASCII LOGO——启动欢迎页与退出告别的单一视觉来源。
//!
//! 纯前端资产（宪法分层：呈现归 `tui_*`，不进核心）。字形为手工拼排
//! 的 ANSI Shadow 体（C/L/A/T 各 8 列直排拼接）；其中 T 的竖笔画从
//! 原版的右置改为横杠正下居中——右置的"顶横杠 + 右竖笔"读似数字 7
//!（2026-08-19 用户反馈）。歧义宽字符（╗ ═ ║ …）按 unicode-width
//! 默认口径（非 CJK）为窄体 1 列，与 ratatui 渲染一致，测试锁定每行
//! 等宽。

use crate::tui::theme;
use ratatui::text::{Line, Span};
use std::io::{self, IsTerminal, Write};

const LOGO_LINES: [&str; 6] = [
    " ██████╗██╗      █████╗ ███████╗",
    "██╔════╝██║     ██╔══██╗╚══██══╝",
    "██║     ██║     ███████║   ██║  ",
    "██║     ██║     ██╔══██║   ██║  ",
    "╚██████╗███████╗██║  ██║   ██║  ",
    " ╚═════╝╚══════╝╚═╝  ╚═╝   ╚═╝  ",
];
pub(super) const WIDTH: u16 = 32;
pub(super) const HEIGHT: u16 = LOGO_LINES.len() as u16;

pub(crate) fn animated(time: f64) -> Vec<Line<'static>> {
    let p = theme::current();
    let phase = (time / 4.0).fract() / 0.32;
    let breath = (time * std::f64::consts::TAU / 5.0).cos() * 0.06 + 0.06;
    LOGO_LINES
        .iter()
        .enumerate()
        .map(|(row, text)| {
            Line::from(
                text.chars()
                    .enumerate()
                    .map(|(col, ch)| {
                        let diag = (col as f64 / 31.0 + (5 - row) as f64 / 5.0) * 0.5;
                        let distance = (phase - diag).abs();
                        let light = if phase <= 1.0 && distance < 0.18 {
                            (distance / 0.18 * std::f64::consts::FRAC_PI_2).cos()
                        } else {
                            0.0
                        };
                        Span::styled(
                            ch.to_string(),
                            ratatui::style::Style::default().fg(theme::blend(
                                p.accent_brand,
                                p.accent_brand_high,
                                (light + breath).min(1.0),
                            )),
                        )
                    })
                    .collect::<Vec<_>>(),
            )
        })
        .collect()
}

/// 退出告别的 stdout 纯文本（ANSI 着色由 [`print_farewell`] 统一处理，
/// 文本本身可测）。
#[cfg(test)]
pub(crate) fn farewell_text() -> String {
    farewell_text_localized(clat_core::client_ports::presentation::LocaleContext::default())
}
fn farewell_text_localized(locale: clat_core::client_ports::presentation::LocaleContext) -> String {
    // 上、下各一个空行包夹 LOGO + 版本行：与恢复主屏后的提示符和
    // 之前的输出都隔出呼吸感（与 opencode 退出画面一致）。
    let mut out = String::from("\n");
    for line in LOGO_LINES {
        out.push_str(line);
        out.push('\n');
    }
    out.push('\n');
    out.push_str(&format!(
        "clat v{} — {}\n\n",
        env!("CARGO_PKG_VERSION"),
        locale.text("tui.runtime_tagline")
    ));
    out
}

/// 终端恢复主屏后打印告别 LOGO。仅在 stdout 为 TTY 时输出（TUI 之外
/// 重定向的场景不污染管道）；失败静默——告别是纯装饰，不影响退出码。
pub(crate) fn print_farewell(locale: clat_core::client_ports::presentation::LocaleContext) {
    if !io::stdout().is_terminal() {
        return;
    }
    let dim = "\x1b[2m";
    let reset = "\x1b[0m";
    let text = farewell_text_localized(locale);
    // 只裁最后一个换行再由 writeln 补回——版本行下的尾部空行必须
    // 保留，不能用 trim_end_matches 把它一并裁掉。
    let _ = writeln!(
        io::stdout(),
        "{dim}{}{reset}",
        text.strip_suffix('\n').unwrap_or(&text)
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use unicode_width::UnicodeWidthStr;

    /// LOGO 每行的字符数与显示列数（字模契约）。
    #[test]
    fn logo_lines_form_a_rectangle() {
        for line in LOGO_LINES {
            assert_eq!(
                line.chars().count(),
                usize::from(WIDTH),
                "glyph rows must have equal char counts"
            );
            assert_eq!(
                line.width(),
                usize::from(WIDTH),
                "display width must equal char count (ambiguous-width glyphs stay narrow)"
            );
        }
    }

    #[test]
    fn farewell_names_the_version() {
        let text = farewell_text();
        // 上、下空行 + 6 行 LOGO + 空行 + 版本行，与 LOGO_LINES 联动。
        assert!(
            text.starts_with('\n'),
            "farewell breathes: blank line first"
        );
        assert!(text.ends_with("\n\n"), "farewell breathes: blank line last");
        assert!(text.contains(concat!("clat v", env!("CARGO_PKG_VERSION"))));
        assert_eq!(text.lines().count(), LOGO_LINES.len() + 4);
    }

    #[test]
    fn welcome_flash_preserves_logo_glyphs() {
        for time in [0.0, 0.6, 2.0] {
            let logo: Vec<String> = animated(time)
                .iter()
                .map(|line| {
                    line.spans
                        .iter()
                        .map(|span| span.content.as_ref())
                        .collect()
                })
                .collect();
            assert_eq!(logo, LOGO_LINES);
        }
    }
}
