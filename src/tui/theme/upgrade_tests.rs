use super::*;

#[test]
fn context_bar_color_interpolates_from_normal_to_warning_to_error() {
    use crate::tui::render::chrome::context_color;
    set_mode(ThemeMode::Dark);
    let p = current();
    assert_eq!(
        context_color(0.2),
        blend(p.text_primary, p.accent_user, 0.4)
    );
    // The user accent holds through the calm plateau. Warning is exact at
    // 75%, and only a nearly full window is the error color.
    assert_eq!(context_color(0.60), p.accent_user);
    assert_eq!(context_color(0.75), p.accent_warning);
    assert_eq!(context_color(0.82), p.accent_warning);
    assert_eq!(context_color(0.97), p.accent_error);
    set_mode(ThemeMode::Terminal);
    assert_eq!(context_color(0.40), current().text_primary);
    assert_eq!(context_color(0.80), current().accent_warning);
    color_support::TEST_LEVEL.set(ColorLevel::None);
    set_mode(ThemeMode::Dark);
    assert_eq!(context_color(0.2), Color::Reset);
    color_support::TEST_LEVEL.set(ColorLevel::TrueColor);
    set_mode(ThemeMode::Dark);
}

#[test]
fn theme_quantization_handles_truecolor_256_ansi16_and_no_color() {
    let c = Color::Rgb(128, 128, 128);
    assert_eq!(quantize(c, ColorLevel::TrueColor), c);
    assert_eq!(quantize(c, ColorLevel::Ansi256), Color::Indexed(244));
    for mode in [ThemeMode::Dark, ThemeMode::Light] {
        let p = Palette::new(mode, ColorLevel::Basic);
        for surface in [
            p.bg_light,
            p.bg_dark,
            p.bg_hover,
            p.bg_visual,
            p.bg_highlight,
        ] {
            assert_ne!(surface, p.bg_base);
        }
        assert_ne!(p.prompt_border, p.prompt_border_active);
        let indexed = Palette::new(mode, ColorLevel::Ansi256);
        assert!(
            [
                indexed.bg_base,
                indexed.bg_dark,
                indexed.bg_light,
                indexed.bg_highlight,
                indexed.bg_hover,
                indexed.bg_visual,
                indexed.text_primary,
                indexed.text_secondary,
                indexed.gray_bright,
                indexed.gray,
                indexed.gray_dim,
                indexed.prompt_border,
                indexed.prompt_border_active,
                indexed.modal_border,
                indexed.accent_brand,
                indexed.accent_brand_high,
                indexed.accent_user,
                indexed.accent_thinking,
                indexed.accent_running,
                indexed.accent_success,
                indexed.accent_warning,
                indexed.accent_error,
                indexed.accent_plan,
                indexed.accent_model,
                indexed.diff_insert_bg,
                indexed.diff_insert_emph,
                indexed.diff_delete_bg,
                indexed.diff_delete_emph,
                indexed.path,
                indexed.command,
                indexed.fuzzy_accent
            ]
            .into_iter()
            .chain(indexed.headings)
            .all(|c| matches!(c, Color::Indexed(_)))
        );
        assert_eq!(
            Palette::new(mode, ColorLevel::None).accent_brand,
            Color::Reset
        );
    }
}

#[test]
fn terminal_theme_is_strictly_bandless_and_polarity_safe() {
    for level in [
        ColorLevel::TrueColor,
        ColorLevel::Ansi256,
        ColorLevel::Basic,
        ColorLevel::None,
    ] {
        let p = Palette::new(ThemeMode::Terminal, level);
        assert!(
            [
                p.bg_base,
                p.bg_light,
                p.bg_dark,
                p.bg_highlight,
                p.bg_hover,
                p.bg_visual,
                p.diff_insert_bg,
                p.diff_delete_bg,
                p.diff_insert_emph,
                p.diff_delete_emph
            ]
            .iter()
            .all(|c| *c == Color::Reset)
        );
        assert!(p.selection().add_modifier.contains(Modifier::REVERSED));
    }
}

#[test]
fn osc12_sequence_formats_hex_and_skips_terminal_and_no_color() {
    use appearance::cursor_sequence;
    assert_eq!(
        cursor_sequence(ThemeMode::Dark, ColorLevel::TrueColor).as_deref(),
        Some("\x1b]12;#7aa2f7\x1b\\")
    );
    assert_eq!(
        cursor_sequence(ThemeMode::Terminal, ColorLevel::TrueColor),
        None
    );
    assert_eq!(cursor_sequence(ThemeMode::Dark, ColorLevel::None), None);
}
