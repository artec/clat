use ratatui::style::Color;
#[cfg(not(test))]
use std::{env, io::IsTerminal, sync::OnceLock};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ColorLevel {
    None,
    Basic,
    Ansi256,
    TrueColor,
}

#[cfg(test)]
thread_local! {pub(super) static TEST_LEVEL:std::cell::Cell<ColorLevel>=const{std::cell::Cell::new(ColorLevel::TrueColor)};}
pub(crate) fn level() -> ColorLevel {
    #[cfg(test)]
    {
        TEST_LEVEL.get()
    }
    #[cfg(not(test))]
    {
        detected_level()
    }
}
#[cfg(not(test))]
fn detected_level() -> ColorLevel {
    static LEVEL: OnceLock<ColorLevel> = OnceLock::new();
    *LEVEL.get_or_init(|| {
        if env::var_os("NO_COLOR").is_some() {
            return ColorLevel::None;
        }
        let term = env::var("TERM").unwrap_or_default();
        let program = env::var("TERM_PROGRAM").unwrap_or_default();
        let colorterm = env::var("COLORTERM")
            .unwrap_or_default()
            .to_ascii_lowercase();
        if ["truecolor", "24bit"].iter().any(|s| colorterm.contains(s))
            || matches!(
                program.as_str(),
                "iTerm.app" | "ghostty" | "WezTerm" | "vscode" | "WarpTerminal" | "rio"
            )
            || ["WT_SESSION", "KITTY_WINDOW_ID", "ALACRITTY_LOG", "FOOT"]
                .iter()
                .any(|s| env::var_os(s).is_some())
        {
            ColorLevel::TrueColor
        } else if term.contains("256color") || program == "Apple_Terminal" {
            ColorLevel::Ansi256
        } else if term == "dumb" {
            ColorLevel::None
        } else if (cfg!(windows) && !crate::tui::glyphs::legacy())
            || !std::io::stdout().is_terminal()
        {
            ColorLevel::TrueColor
        } else {
            ColorLevel::Basic
        }
    })
}
const CUBE: [u8; 6] = [0, 95, 135, 175, 215, 255];
const BASIC: [(Color, (u8, u8, u8)); 16] = [
    (Color::Black, (0, 0, 0)),
    (Color::Red, (128, 0, 0)),
    (Color::Green, (0, 128, 0)),
    (Color::Yellow, (128, 128, 0)),
    (Color::Blue, (0, 0, 128)),
    (Color::Magenta, (128, 0, 128)),
    (Color::Cyan, (0, 128, 128)),
    (Color::Gray, (192, 192, 192)),
    (Color::DarkGray, (128, 128, 128)),
    (Color::LightRed, (255, 0, 0)),
    (Color::LightGreen, (0, 255, 0)),
    (Color::LightYellow, (255, 255, 0)),
    (Color::LightBlue, (0, 0, 255)),
    (Color::LightMagenta, (255, 0, 255)),
    (Color::LightCyan, (0, 255, 255)),
    (Color::White, (255, 255, 255)),
];

pub(super) fn rgb(c: Color) -> Option<(u8, u8, u8)> {
    match c {
        Color::Rgb(r, g, b) => Some((r, g, b)),
        Color::Indexed(i @ 16..=231) => {
            let n = (i - 16) as usize;
            Some((CUBE[n / 36], CUBE[n / 6 % 6], CUBE[n % 6]))
        }
        Color::Indexed(i @ 232..=255) => {
            let v = 8 + 10 * (i - 232);
            Some((v, v, v))
        }
        _ => BASIC.iter().find(|(name, _)| *name == c).map(|(_, v)| *v),
    }
}
fn distance((r, g, b): (u8, u8, u8), (x, y, z): (u8, u8, u8)) -> u32 {
    [r.abs_diff(x), g.abs_diff(y), b.abs_diff(z)]
        .iter()
        .map(|v| u32::from(*v).pow(2))
        .sum()
}
pub(crate) fn quantize(c: Color, level: ColorLevel) -> Color {
    if level == ColorLevel::None {
        return Color::Reset;
    }
    let Color::Rgb(r, g, b) = c else { return c };
    match level {
        ColorLevel::Basic => {
            BASIC
                .iter()
                .min_by_key(|(_, v)| distance((r, g, b), *v))
                .unwrap()
                .0
        }
        ColorLevel::Ansi256 => {
            let idx = |v: u8| {
                CUBE.iter()
                    .enumerate()
                    .min_by_key(|(_, x)| v.abs_diff(**x))
                    .unwrap()
                    .0 as u8
            };
            let cube = Color::Indexed(16 + 36 * idx(r) + 6 * idx(g) + idx(b));
            let mean = (i32::from(r) + i32::from(g) + i32::from(b)) / 3;
            let gray = Color::Indexed(232 + ((mean - 8 + 5) / 10).clamp(0, 23) as u8);
            if distance((r, g, b), rgb(gray).unwrap()) < distance((r, g, b), rgb(cube).unwrap()) {
                gray
            } else {
                cube
            }
        }
        _ => c,
    }
}
