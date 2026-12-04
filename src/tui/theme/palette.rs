use super::{Color, ColorLevel, Modifier, Style, ThemeMode, quantize};

#[derive(Clone, Copy, Debug)]
pub(crate) struct Palette {
    pub bg_base: Color,
    pub bg_dark: Color,
    pub bg_light: Color,
    pub bg_highlight: Color,
    pub bg_hover: Color,
    pub bg_visual: Color,
    pub text_primary: Color,
    pub text_secondary: Color,
    pub gray_bright: Color,
    pub gray: Color,
    pub gray_dim: Color,
    pub prompt_border: Color,
    pub prompt_border_active: Color,
    pub modal_border: Color,
    pub accent_brand: Color,
    pub accent_brand_high: Color,
    pub accent_user: Color,
    pub accent_thinking: Color,
    pub accent_running: Color,
    pub accent_success: Color,
    pub accent_warning: Color,
    pub accent_error: Color,
    pub accent_plan: Color,
    pub accent_model: Color,
    pub diff_insert_bg: Color,
    pub diff_insert_emph: Color,
    pub diff_delete_bg: Color,
    pub diff_delete_emph: Color,
    pub path: Color,
    pub command: Color,
    pub fuzzy_accent: Color,
    pub headings: [Color; 3],
    pub syntax_keyword: Color,
    pub syntax_string: Color,
}

const BG_BASE: [u32; 5] = [0x141414, 0xEEEEEE, 0x24283B, 0x232136, 0x030304];
const BG_DARK: [u32; 5] = [0x1C1C1C, 0xE4E4E4, 0x1F2335, 0x2A273F, 0x0B0D11];
const BG_LIGHT: [u32; 5] = [0x242424, 0xDEDEDE, 0x292E42, 0x393552, 0x0F1216];
const BG_HIGHLIGHT: [u32; 5] = [0x28282C, 0xD6D6DC, 0x2F354D, 0x44415A, 0x181C24];
const BG_HOVER: [u32; 5] = [0x2C2C30, 0xD0D0D6, 0x28314C, 0x44415A, 0x242034];
const BG_VISUAL: [u32; 5] = [0x36363C, 0xC6CAD4, 0x283457, 0x56526E, 0x343048];
const TEXT_PRIMARY: [u32; 5] = [0xE1E1E1, 0x262626, 0xC0CAF5, 0xE0DEF4, 0xE4E4E4];
const TEXT_SECONDARY: [u32; 5] = [0xC8C8C8, 0x444444, 0xA9B1D6, 0x908CAA, 0xBEBEBE];
const GRAY_BRIGHT: [u32; 5] = [0x787878, 0x626262, 0x737AA2, 0x908CAA, 0xA0A6B0];
const GRAY: [u32; 5] = [0x6C6C6C, 0x767676, 0x565F89, 0x6E6A86, 0x81868F];
const GRAY_DIM: [u32; 5] = [0x585858, 0xA5A5A5, 0x3B4261, 0x44415A, 0x5E646C];
const PROMPT_BORDER: [u32; 5] = [0x323237, 0xC8C8CD, 0x3C4B78, 0x44415A, 0x242034];
const PROMPT_BORDER_ACTIVE: [u32; 5] = [0x505058, 0x9EA2B0, 0x4B5C8C, 0x56526E, 0x343048];
const MODAL_BORDER: [u32; 5] = [0x4A4A52, 0xB2B4BC, 0x4B5C8C, 0x56526E, 0x343048];
const ACCENT_BRAND: [u32; 5] = [0x5B8DF0, 0x2859C5, 0x7AA2F7, 0xC4A7E7, 0x9B7ECE];
const ACCENT_BRAND_HIGH: [u32; 5] = [0xD3E2FF, 0x6897F5, 0xC0CAF5, 0xE0DEF4, 0xC4A7E7];
const ACCENT_USER: [u32; 5] = [0x7AA2F7, 0x2F64D2, 0x7AA2F7, 0xE0DEF4, 0xC4A7E7];
const ACCENT_THINKING: [u32; 5] = [0xBB9AF7, 0x7D4BC6, 0xBB9AF7, 0xC4A7E7, 0x9B7ECE];
const ACCENT_RUNNING: [u32; 5] = [0x7DCFFF, 0x0082AA, 0xBB9AF7, 0x9CCFD8, 0x7DCFDF];
const ACCENT_SUCCESS: [u32; 5] = [0x9ECE6A, 0x378E23, 0x9ECE6A, 0x9CCFD8, 0x50B48C];
const ACCENT_WARNING: [u32; 5] = [0xE0AF68, 0xA27612, 0xE0AF68, 0xF6C177, 0xEBD96E];
const ACCENT_ERROR: [u32; 5] = [0xF7768E, 0xCD3048, 0xF7768E, 0xEB6F92, 0xDC5A64];
const ACCENT_PLAN: [u32; 5] = [0xFFDB8D, 0xA8780A, 0xE6B432, 0xF6C177, 0xF1BD00];
const ACCENT_MODEL: [u32; 5] = [0x1ABC9C, 0x0A8E70, 0x1ABC9C, 0x3E8FB0, 0x7DCFDF];
const DIFF_INSERT_BG: [u32; 5] = [0x0E3316, 0xDAF2DC, 0x0F4114, 0x192D37, 0x0A231E];
const DIFF_INSERT_EMPH: [u32; 5] = [0x1C5C2A, 0xB2E3B6, 0x1D6826, 0x284A5A, 0x16463C];
const DIFF_DELETE_BG: [u32; 5] = [0x420E14, 0xF5DADE, 0x550F14, 0x371E28, 0x2D0F19];
const DIFF_DELETE_EMPH: [u32; 5] = [0x741B25, 0xEAAEB8, 0x851D25, 0x5B3040, 0x581D31];

const H1: [u32; 5] = [0x1ABC9C, 0x0A8E70, 0x1ABC9C, 0xE0DEF4, 0xE4E4E4];
const H2: [u32; 5] = [0x7AA2F7, 0x2F64D2, 0x7AA2F7, 0x9CCFD8, 0xC4A7E7];
const H3: [u32; 5] = [0xBB9AF7, 0x7D4BC6, 0xFF9E64, 0xC4A7E7, 0x9B7ECE];
const SYNTAX_KEYWORD: [u32; 5] = [0xBB9AF7, 0x7D4BC6, 0xBB9AF7, 0x3E8FB0, 0x9B7ECE];
const SYNTAX_STRING: [u32; 5] = [0x9ECE6A, 0x378E23, 0x9ECE6A, 0xF6C177, 0x50B48C];

impl Palette {
    pub fn new(kind: ThemeMode, level: ColorLevel) -> Self {
        let i = kind as usize;
        let mut palette = Self {
            bg_base: slot(BG_BASE, Color::Reset, i, level),
            bg_dark: slot(BG_DARK, Color::Reset, i, level),
            bg_light: slot(BG_LIGHT, Color::Reset, i, level),
            bg_highlight: slot(BG_HIGHLIGHT, Color::Reset, i, level),
            bg_hover: slot(BG_HOVER, Color::Reset, i, level),
            bg_visual: slot(BG_VISUAL, Color::Reset, i, level),
            text_primary: slot(TEXT_PRIMARY, Color::Reset, i, level),
            text_secondary: slot(TEXT_SECONDARY, Color::Reset, i, level),
            gray_bright: slot(GRAY_BRIGHT, Color::Reset, i, level),
            gray: slot(GRAY, Color::Reset, i, level),
            gray_dim: slot(GRAY_DIM, Color::DarkGray, i, level),
            prompt_border: slot(PROMPT_BORDER, Color::DarkGray, i, level),
            prompt_border_active: slot(PROMPT_BORDER_ACTIVE, Color::Reset, i, level),
            modal_border: slot(MODAL_BORDER, Color::DarkGray, i, level),
            accent_brand: slot(ACCENT_BRAND, Color::Blue, i, level),
            accent_brand_high: slot(ACCENT_BRAND_HIGH, Color::LightBlue, i, level),
            accent_user: slot(ACCENT_USER, Color::Cyan, i, level),
            accent_thinking: slot(ACCENT_THINKING, Color::Magenta, i, level),
            accent_running: slot(ACCENT_RUNNING, Color::Cyan, i, level),
            accent_success: slot(ACCENT_SUCCESS, Color::Green, i, level),
            accent_warning: slot(ACCENT_WARNING, Color::Yellow, i, level),
            accent_error: slot(ACCENT_ERROR, Color::Red, i, level),
            accent_plan: slot(ACCENT_PLAN, Color::Yellow, i, level),
            accent_model: slot(ACCENT_MODEL, Color::Cyan, i, level),
            diff_insert_bg: slot(DIFF_INSERT_BG, Color::Reset, i, level),
            diff_insert_emph: slot(DIFF_INSERT_EMPH, Color::Reset, i, level),
            diff_delete_bg: slot(DIFF_DELETE_BG, Color::Reset, i, level),
            diff_delete_emph: slot(DIFF_DELETE_EMPH, Color::Reset, i, level),
            syntax_keyword: slot(SYNTAX_KEYWORD, Color::Magenta, i, level),
            syntax_string: slot(SYNTAX_STRING, Color::Green, i, level),
            path: slot(
                [0xE0AF68, 0x92551C, 0xFF9E64, 0xEA9A97, 0xE6A56A],
                Color::Yellow,
                i,
                level,
            ),
            command: slot(ACCENT_PLAN, Color::Yellow, i, level),
            fuzzy_accent: slot(
                [0x7AA2F7, 0x2F64D2, 0x7DCFFF, 0xF6C177, 0xC4A7E7],
                Color::Cyan,
                i,
                level,
            ),
            headings: [H1, H2, H3].map(|colors| slot(colors, Color::Reset, i, level)),
        };
        palette.adjust_contrast(level, kind);
        palette
    }
    fn adjust_contrast(&mut self, level: ColorLevel, kind: ThemeMode) {
        #[cfg(windows)]
        if matches!(level, ColorLevel::TrueColor | ColorLevel::Ansi256)
            && kind != ThemeMode::Terminal
        {
            let light = kind == ThemeMode::Light;
            let boost = |c, delta| {
                let Some((r, g, b)) = super::color_support::rgb(c) else {
                    return c;
                };
                let shift = |v: u8| {
                    if light {
                        v.saturating_sub(delta)
                    } else {
                        v.saturating_add(delta)
                    }
                };
                quantize(Color::Rgb(shift(r), shift(g), shift(b)), level)
            };
            self.bg_light = boost(self.bg_light, 28);
            self.prompt_border = boost(self.prompt_border, 40);
            self.prompt_border_active = boost(self.prompt_border_active, 60);
        }
        if level == ColorLevel::Basic && kind != ThemeMode::Terminal {
            let light = kind == ThemeMode::Light;
            self.bg_base = if light { Color::White } else { Color::Black };
            self.bg_light = if light { Color::Gray } else { Color::DarkGray };
            self.bg_visual = self.bg_light;
            self.bg_dark = self.bg_light;
            self.bg_hover = self.bg_light;
            self.bg_highlight = self.bg_light;
            self.prompt_border_active = if light { Color::Black } else { Color::White };
            self.modal_border = if light { Color::DarkGray } else { Color::Gray };
            self.diff_insert_bg = Color::Reset;
            self.diff_insert_emph = Color::Reset;
            self.diff_delete_bg = Color::Reset;
            self.diff_delete_emph = Color::Reset;
            self.text_primary = if light { Color::Black } else { Color::White };
            self.prompt_border = if light { Color::DarkGray } else { Color::Gray };
        }
    }
    pub fn is_bandless(self) -> bool {
        self.bg_visual == Color::Reset
    }
    pub fn muted(self) -> Style {
        let base = Style::default().fg(self.gray_bright);
        if self.is_bandless() {
            base.add_modifier(Modifier::DIM)
        } else {
            base
        }
    }
    pub fn dim(self) -> Style {
        self.muted().fg(self.gray)
    }
    pub fn selection(self) -> Style {
        if self.is_bandless() {
            Style::default().add_modifier(Modifier::REVERSED)
        } else {
            Style::default()
                .bg(self.bg_visual)
                .fg(self.text_primary)
                .add_modifier(Modifier::BOLD)
        }
    }
}

fn slot(values: [u32; 5], terminal: Color, i: usize, level: ColorLevel) -> Color {
    let color = values.get(i).map_or(terminal, |v| {
        Color::Rgb((v >> 16) as u8, (v >> 8) as u8, *v as u8)
    });
    quantize(color, level)
}
