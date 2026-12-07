use super::*;
use crate::tui::{glyphs, theme, theme::appearance::Appearance};
use ratatui::{layout::Rect, style::Modifier};

fn prefs(h: &Harness) -> serde_json::Value {
    let path = h
        .app
        .appearance
        .path
        .as_ref()
        .expect("isolated preferences");
    serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
}

fn click(h: &mut Harness, rect: Rect) {
    assert!(!rect.is_empty());
    h.event(UiEvent::Terminal(Event::Mouse(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: rect.x,
        row: rect.y,
        modifiers: KeyModifiers::NONE,
    })));
}

#[test]
fn theme_preferences_roundtrip_preserves_existing_language_key() {
    let h = Harness::trusted("appearance-merge", 80, 24);
    let appearance = &h.app.appearance;
    appearance
        .save(json!({"language":"zh-Hant","unrelated":17}))
        .unwrap();
    appearance.save(json!({"tuiTheme":"rose-pine"})).unwrap();
    assert_eq!(
        prefs(&h),
        json!({"language":"zh-Hant","unrelated":17,"tuiTheme":"rose-pine"})
    );
    assert_eq!(
        Appearance::read(appearance.path.clone()).preference,
        theme::ThemePreference::Fixed(theme::ThemeMode::RosePine)
    );
}

#[test]
fn theme_picker_live_previews_reverts_on_escape_and_persists_on_enter() {
    let mut h = Harness::trusted("appearance-preview", 80, 24);
    assert!(h.app.handle_local_presentation_command("/theme dark"));
    let saved = prefs(&h);
    h.app.handle_local_presentation_command("/theme");
    h.key(KeyCode::Down);
    h.key(KeyCode::Down);
    assert_eq!(theme::current_mode(), theme::ThemeMode::TokyoNight);
    assert_eq!(prefs(&h), saved);
    h.key(KeyCode::Esc);
    assert_eq!(theme::current_mode(), theme::ThemeMode::Dark);
    assert_eq!(prefs(&h), saved);
    h.app.handle_local_presentation_command("/theme");
    h.key(KeyCode::Down);
    h.key(KeyCode::Enter);
    assert_eq!(prefs(&h)["tuiTheme"], "clat-day");
    assert!(h.app.theme_picker.is_none());
}

#[test]
fn composer_rounded_border_embeds_session_title_and_status_badges() {
    let mut h = Harness::trusted("appearance-composer", 80, 24);
    h.app.session_title = Some("Geometry".into());
    h.app.config.model = "fixture-model".into();
    h.app
        .application
        .as_mut()
        .unwrap()
        .set_plan_mode(true)
        .unwrap();
    h.draw();
    let r = h.app.input_area;
    let b = h.terminal.backend().buffer();
    for (x, y, s) in [
        (r.x, r.y, glyphs::choose("╭", "┌")),
        (r.right() - 1, r.y, glyphs::choose("╮", "┐")),
        (r.x, r.bottom() - 1, glyphs::choose("╰", "└")),
        (r.right() - 1, r.bottom() - 1, glyphs::choose("╯", "┘")),
    ] {
        assert_eq!(b[(x, y)].symbol(), s);
        assert_eq!(b[(x, y)].fg, theme::current().accent_plan);
    }
    assert!(picker_row_text(b, r.y, r.x, r.right()).contains("Geometry"));
    let bottom = picker_row_text(b, r.bottom() - 1, r.x, r.right());
    assert!(
        bottom.contains("fixture-model") && bottom.contains("Project Write"),
        "{bottom}"
    );
    let marker = glyphs::prompt_arrow().chars().next().unwrap().to_string();
    assert_eq!(
        b[(r.x + 1, r.y + 1)].symbol(),
        " ",
        "{marker} sits one column in"
    );
    assert_eq!(b[(r.x + 2, r.y + 1)].symbol(), marker);
    assert_eq!(b[(r.right() - 2, r.y)].symbol(), "─");
    assert_eq!(b[(r.right() - 2, r.bottom() - 1)].symbol(), "─");
    assert_ne!(b[(r.right() - 3, r.y)].symbol(), "─");
    assert_ne!(b[(r.right() - 3, r.bottom() - 1)].symbol(), "─");
}

#[test]
fn limited_color_theme_picker_explains_restriction_and_restores_original() {
    let mut h = Harness::trusted("appearance-low-color", 120, 30);
    theme::test_color_level(theme::ColorLevel::Ansi256);
    h.app.handle_local_presentation_command("/theme dark");
    h.app.handle_local_presentation_command("/theme");
    h.key(KeyCode::Down);
    assert_eq!(theme::current_mode(), theme::ThemeMode::Light);
    h.key(KeyCode::Down);
    assert_eq!(theme::current_mode(), theme::ThemeMode::Dark);
    let projection = h.draw_projection();
    assert!(
        projection.contains("requires a truecolor terminal"),
        "{projection}"
    );
    theme::test_color_level(theme::ColorLevel::TrueColor);
}
#[test]
fn composer_border_tracks_risk_and_armed_goal() {
    let mut h = Harness::trusted("composer-risk-goal", 80, 24);
    h.app
        .application
        .as_ref()
        .unwrap()
        .set_permission_mode(crate::PermissionMode::FullAccess)
        .unwrap();
    h.draw();
    let r = h.app.input_area;
    assert_eq!(
        h.terminal.backend().buffer()[(r.x, r.y)].fg,
        theme::current().accent_warning
    );
    let application = h.app.application.as_ref().unwrap();
    application
        .set_permission_mode(crate::PermissionMode::ProjectWrite)
        .unwrap();
    crate::test_support::configure_test_model(application);
    application
        .goal_create(
            "complete the fixture",
            crate::goal::GoalAcceptance::User,
            Default::default(),
            true,
        )
        .unwrap();
    h.draw();
    assert_eq!(
        h.terminal.backend().buffer()[(r.x, r.y)].fg,
        theme::current().accent_success
    );
}
#[test]
fn compact_mode_reclaims_vertical_rows_and_persists() {
    let mut h = Harness::trusted("appearance-compact", 80, 24);
    h.draw();
    let before = h.app.conversation_area;
    assert!(h.app.handle_local_presentation_command("/compact-ui"));
    h.draw();
    assert!(h.app.conversation_area.height > before.height);
    assert!(Appearance::read(h.app.appearance.path.clone()).compact);
    h.app.handle_local_presentation_command("/ui compact");
    h.draw();
    assert_eq!(h.app.conversation_area, before);
}

#[test]
fn pasted_chip_renders_with_paste_badge_style_and_preserves_cursor_mapping() {
    let mut h = Harness::trusted("appearance-paste", 80, 24);
    let source = (0..10)
        .map(|i| format!("粘贴第 {i} 行"))
        .collect::<Vec<_>>()
        .join("\n");
    h.app.input.insert_str("ab");
    h.app.input.insert_paste_localized(&source, h.app.locale);
    h.draw();
    let r = h.app.input_area;
    let y = r.y + 1;
    let b = h.terminal.backend().buffer();
    let first = (r.x..r.right())
        .find(|&x| b[(x, y)].symbol() == "[")
        .unwrap();
    let last = (first..r.right())
        .find(|&x| b[(x, y)].symbol() == "]")
        .unwrap();
    for x in first..=last {
        assert_eq!(b[(x, y)].bg, theme::current().bg_dark);
    }
    assert_eq!(
        h.terminal.backend_mut().get_cursor_position().unwrap().x,
        last + 1
    );
    assert_eq!(h.app.input.expanded_text(), format!("ab{source}"));
}

#[test]
fn welcome_frames_the_logo_when_it_fits_and_keeps_model_guidance_outside() {
    for (w, h, logo, frame) in [
        (100, 30, true, true),
        (40, 20, true, false),
        (36, 10, false, false),
    ] {
        let mut ui = Harness::trusted("appearance-hero", w, h);
        ui.draw();
        let r = ui.app.layout.body;
        let b = ui.terminal.backend().buffer();
        let rows = (r.y..r.bottom())
            .map(|y| picker_row_text(b, y, r.x, r.right()))
            .collect::<Vec<_>>()
            .join("\n");
        assert_eq!(rows.contains("█"), logo, "{rows}");
        assert_eq!(rows.contains(glyphs::choose("╭", "┌")), frame, "{rows}");
        assert!(rows.contains("/model"), "{rows}");
        if frame {
            let boundary = rows.find(glyphs::choose("╰", "└")).unwrap();
            assert!(rows[..boundary].contains("█"));
            assert!(rows.find("/model").unwrap() > boundary, "{rows}");
        }
    }
}

#[test]
fn turn_status_row_is_zero_height_when_idle_and_clickable_when_running() {
    let mut h = harness_native("appearance-turn-stop", true);
    h.draw();
    assert!(h.app.layout.stop.is_empty());
    h.app.running = true;
    h.draw();
    let stop = h.app.layout.stop;
    assert_eq!(stop.height, 1);
    click(&mut h, stop);
    assert!(h.app.cancel_requested);
}

#[test]
fn modal_frame_uses_rounded_border_neutral_chrome_and_close_button_hit() {
    let mut h = Harness::trusted("appearance-close", 80, 24);
    h.key_with_modifiers(KeyCode::Char('p'), KeyModifiers::CONTROL);
    h.draw();
    let close = h.app.layout.close.get();
    let b = h.terminal.backend().buffer();
    assert_eq!(b[(close.x, close.y)].symbol(), "[");
    let corner = (0..close.x)
        .find(|&x| b[(x, close.y)].symbol() == glyphs::choose("╭", "┌"))
        .unwrap();
    assert_eq!(b[(corner, close.y)].fg, theme::current().modal_border);
    click(&mut h, close);
    assert!(h.app.p1.command_palette.is_none());
    let r = Rect::new(0, 0, 20, 5);
    let mut b = ratatui::buffer::Buffer::empty(r);
    ratatui::widgets::Widget::render(crate::tui::popup::modal_block("risk", true), r, &mut b);
    assert_eq!(b[(0, 0)].fg, theme::current().accent_warning);
}

fn matched(h: &Harness, query: &str) -> bool {
    let b = h.terminal.backend().buffer();
    (0..b.area.height).any(|y| {
        let hits = (0..b.area.width)
            .filter_map(|x| {
                let c = &b[(x, y)];
                (c.fg == theme::current().fuzzy_accent && c.modifier.contains(Modifier::BOLD))
                    .then(|| c.symbol())
            })
            .collect::<String>()
            .to_lowercase();
        hits.contains(query)
    })
}

fn rounds(tag: &str, count: usize, width: u16) -> Harness {
    let mut h = Harness::trusted(tag, width, 26);
    for i in 0..count {
        h.app.conversation.push_user(format!("question {i}"));
        h.app.conversation.begin_live_round();
        h.app
            .conversation
            .push_assistant_for_test(&"body\n\n".repeat(24));
        h.app.conversation.finish_live_round();
    }
    h.draw();
    h
}

fn scroll_to(h: &mut Harness, row: usize) {
    h.app.conversation_scroll_from_bottom = h
        .app
        .conversation_rows
        .saturating_sub(h.app.conversation_visible_rows())
        .saturating_sub(row);
    h.draw();
    assert_eq!(h.app.conversation_start, row);
}

#[test]
fn reading_history_does_not_follow_incoming_stream_rows() {
    let mut h = rounds("stream-reading-anchor", 4, 100);
    h.app.conversation.push_user("new question".into());
    h.app.conversation.open_stream_assistant("fixture", "model");
    h.app.conversation.append_stream_text("start");
    h.draw();
    let start = 15;
    scroll_to(&mut h, start);
    h.app.handle_run_event(RunEvent::ModelStream {
        turn: 1,
        event: crate::model::ModelEvent::TextDelta {
            delta: "\n\nnew streamed paragraph".repeat(24),
        },
    });
    h.draw();
    assert_eq!(h.app.conversation_start, start);
    h.app.jump_to_latest();
    h.draw();
    assert_eq!(h.app.conversation_scroll_from_bottom, 0);
    assert!(h.app.conversation_start > start);
}

#[test]
fn sticky_header_pins_active_turn_and_yields_to_next_turn() {
    let mut h = rounds("appearance-sticky", 2, 100);
    h.app.conversation.set_round_elapsed_for_test(0, 7_388_000);
    let anchors = h.app.conversation.turn_anchors(h.app.card_visibility);
    assert_eq!(anchors.len(), 2);
    scroll_to(&mut h, anchors[0].row + 1);
    assert!(
        h.app.layout.sticky.is_empty(),
        "the first prompt line is still visible"
    );
    scroll_to(&mut h, anchors[0].row + 5);
    let pin = h.app.layout.sticky;
    assert_eq!(pin.height, 3);
    let hand = (pin.x + 4, pin.y + 1);
    assert_eq!(h.app.layout.hover_hit(Some(hand)), Some(pin));
    h.app.layout.pointer = Some(hand);
    assert!(h.app.hover_uses_link_pointer());
    h.app.layout.pointer = None;
    assert!(!h.app.hover_uses_link_pointer());
    let body = h.app.layout.body;
    assert_eq!(
        h.app.unclamped_conversation_row(body.x, body.y),
        Some(h.app.conversation_start + 3)
    );
    let buffer = h.terminal.backend().buffer();
    let pinned = picker_row_text(buffer, pin.y + 1, pin.x, pin.right());
    assert!(
        pinned.contains("question 0"),
        "the question sits on the middle row of the pinned block"
    );
    let clock = sticky_clock(&h, 2, 3, 8);
    assert!(
        pinned.ends_with(&clock),
        "the settled duration sits on the right: {pinned}"
    );
    assert!(
        pinned.find("question 0").unwrap() < pinned.find(&clock).unwrap(),
        "the duration stays to the right of the question"
    );
    assert!(
        !pinned.contains('↑'),
        "the pinned question has no corner mark"
    );
    assert!(
        !picker_row_text(buffer, pin.y + 2, pin.x, pin.right()).contains('─'),
        "the pinned question has no rule under it"
    );
    click(&mut h, pin);
    h.draw();
    assert_eq!(h.app.conversation_start, anchors[0].row);
    scroll_to(&mut h, anchors[1].row - 1);
    assert!(h.app.layout.sticky.is_empty());
}

#[test]
fn sticky_header_keeps_the_question_for_the_viewport_top_at_the_tail() {
    let mut h = rounds("appearance-sticky-at-tail", 1, 100);
    h.app.conversation.push_user("new question".into());
    h.app.conversation.begin_live_round();
    h.app.conversation.push_assistant_for_test("short answer");
    h.app.conversation.finish_live_round();
    h.draw();

    let anchors = h.app.conversation.turn_anchors(h.app.card_visibility);
    let start = h.app.conversation_start;
    assert_eq!(h.app.conversation_scroll_from_bottom, 0);
    assert!(anchors[0].row < start && start < anchors[1].row);
    assert!(anchors[1].row < start + h.app.conversation_visible_rows());
    assert!(!h.app.layout.sticky.is_empty());
    assert_eq!(h.app.layout.sticky_row, anchors[0].row);
}

#[test]
fn scroll_cues_mark_unloaded_and_unseen_rows_and_the_lower_one_jumps_to_the_tail() {
    let mut h = rounds("appearance-scroll-cues", 2, 100);
    assert!(h.app.layout.later.get().is_empty());
    assert!(h.app.layout.earlier.get().is_empty());
    let anchors = h.app.conversation.turn_anchors(h.app.card_visibility);
    scroll_to(&mut h, anchors[0].row + 5);
    let later = h.app.layout.later.get();
    let buffer = h.terminal.backend().buffer();
    assert_eq!(
        buffer[(later.x + 1, later.y)].symbol(),
        glyphs::scroll_down_arrow()
    );
    click(&mut h, later);
    assert_eq!(h.app.conversation_scroll_from_bottom, 0);
    h.draw();
    assert!(h.app.layout.later.get().is_empty());
    h.app.conversation_has_more = true;
    h.draw();
    let earlier = h.app.layout.earlier.get();
    let buffer = h.terminal.backend().buffer();
    assert_eq!(
        buffer[(earlier.x + 1, earlier.y)].symbol(),
        glyphs::scroll_up_arrow()
    );
    let area = h.app.conversation_area;
    assert_eq!(earlier.y + 1, area.y);
    let top = picker_row_text(buffer, area.y, area.x, area.right());
    assert!(
        !top.contains(glyphs::scroll_up_arrow()),
        "the cue stays above the transcript: {top}"
    );
}

#[test]
fn sticky_cover_drops_underlines_from_the_content_underneath() {
    let mut h = Harness::trusted("appearance-sticky-underline", 80, 26);
    h.app.conversation.push_user("pinned question".into());
    h.app.conversation.begin_live_round();
    h.app
        .conversation
        .push_assistant_for_test("see [budget.rs](https://example.com/budget.rs) in the diff");
    for index in 0..8 {
        h.app.conversation.push_user(format!("later {index}"));
    }
    h.app.conversation.finish_live_round();
    h.app.conversation_has_more = true;
    h.draw();
    let link = (0..h.app.conversation_rows)
        .find(|row| {
            h.app
                .conversation
                .row_plain_text(*row, 76, h.app.card_visibility)
                .contains("budget.rs")
        })
        .expect("link row");
    scroll_to(&mut h, link);
    let pin = h.app.layout.sticky;
    assert_eq!(pin.y, h.app.conversation_area.y);
    assert_eq!(h.app.layout.earlier.get().y + 1, pin.y);
    let buffer = h.terminal.backend().buffer();
    for y in pin.y..pin.bottom() {
        for x in pin.x..pin.right() {
            assert!(
                !buffer[(x, y)].modifier.contains(Modifier::UNDERLINED),
                "underline leaked onto the pinned row at ({x}, {y})"
            );
        }
    }
}

#[test]
fn timeline_marks_share_the_scrollbar_and_jump_on_click() {
    let narrow = rounds("appearance-narrow-rail", 5, 60);
    assert!(narrow.app.layout.timeline.is_empty());
    for count in [5, 30] {
        let mut h = rounds("appearance-rail", count, 100);
        let track = h.app.layout.scroll_track.expect("scrollbar with timeline");
        let (tick, target) = h
            .app
            .layout
            .timeline
            .iter()
            .copied()
            .find(|(_, row)| *row > 0 && *row < track.total - track.visible)
            .expect("visible timeline marker");
        assert_eq!(tick.x, track.area.x);
        click(&mut h, tick);
        h.draw();
        assert_eq!(h.app.conversation_start, target);
        assert!(h.app.layout.scrollbar_drag);
    }
}

#[test]
fn conversation_accent_rail_and_copy_excludes_decorative_gutter() {
    let mut h = Harness::trusted("appearance-copy", 100, 36);
    h.app.conversation.push_user("/help @src/tui.rs".into());
    h.app.conversation.open_stream_assistant("fixture", "model");
    h.app.conversation.append_stream_reasoning("reason");
    h.app.conversation.open_tool_card(
        "call".into(),
        "read_file".into(),
        json!({"path":"src/tui.rs"}),
    );
    h.draw();
    let body = h.app.layout.body;
    let width = conversation_wrap_width(h.app.conversation_area);
    let b = h.terminal.backend().buffer();
    let mut runs = 0;
    let mut previous = false;
    for y in body.y..body.bottom() {
        let rail = b[(body.x - 2, y)].symbol() == glyphs::accent_bar();
        if rail && !previous {
            runs += 1;
        }
        previous = rail;
        let plain =
            h.app
                .conversation
                .row_plain_text((y - body.y) as usize, width, h.app.card_visibility);
        assert_eq!(plain.trim_end(), plain);
        assert!(!plain.contains(['┃', '❙', '◆']));
    }
    assert!(runs >= 3, "user, reasoning and tool each own a rail");
}

#[test]
fn settled_fold_rail_uses_the_full_bar_in_the_summary_gray() {
    let mut h = Harness::trusted("fold-rail", 100, 28);
    h.app.conversation.push_user("question".into());
    h.app.conversation.begin_live_round();
    h.app.conversation.push_assistant_for_test("intermediate");
    h.app.conversation.push_assistant_for_test("answer");
    h.app.conversation.finish_live_round();
    h.app.conversation.set_rounds_context(false);
    h.draw();
    let body = h.app.layout.body;
    let buffer = h.terminal.backend().buffer();
    let y = (body.y..body.bottom())
        .find(|y| (body.x..body.right()).any(|x| buffer[(x, *y)].symbol() == "+"))
        .expect("fold summary");
    let rail = &buffer[(body.x - 2, y)];
    let summary = (body.x..body.right())
        .find(|x| buffer[(*x, y)].symbol() == "+")
        .map(|x| &buffer[(x, y)])
        .expect("plus");
    assert_eq!(rail.symbol(), glyphs::accent_bar());
    assert_ne!(rail.symbol(), "❙");
    assert_eq!(rail.fg, summary.fg);
    assert_eq!(rail.fg, theme::style(theme::Role::Dim).fg.unwrap());
}

#[test]
fn copying_numbered_edit_rows_preserves_screen_column_alignment() {
    let mut model = crate::tui::conversation::ConversationModel::new();
    model.open_tool_card(
        "edit".into(),
        "edit_file".into(),
        json!({"path":"x.rs", "old_str":"let old = 12;", "new_str":"let new = 12;"}),
    );
    let mode = ToolCardVisibility::Expanded;
    let rows = model.visible_lines(0, 40, 80, mode);
    let (row, line) = rows
        .iter()
        .enumerate()
        .find_map(|(i, l)| {
            let text = l.to_string();
            text.contains("- let old").then_some((i, text))
        })
        .expect("expanded edit shows the removed line");
    let start = line.find("old").unwrap();
    assert_eq!(model.row_plain_text(row, 80, mode), "- let old = 12;");
    assert_eq!(
        model.row_selection_text(row, 80, mode, start, start + 3),
        "old"
    );
}

#[test]
fn fuzzy_match_highlights_matched_characters_in_palette_and_file_picker() {
    let mut h = Harness::trusted("appearance-fuzzy", 100, 30);
    h.key_with_modifiers(KeyCode::Char('p'), KeyModifiers::CONTROL);
    h.type_text("thm");
    h.draw();
    assert!(matched(&h, "thm"));
    h.key(KeyCode::Esc);
    h.type_text("@mkd");
    let picker = &mut h.app.p1.file_picker;
    picker.apply_ranked_paths(vec!["markdown.rs".into()], "mkd");
    h.draw();
    assert!(matched(&h, "mkd"));
}

#[test]
fn workbench_tabs_switch_by_tab_key_and_mouse_click_preserving_dsh_restriction() {
    let mut local = Harness::trusted("appearance-tabs", 120, 36);
    local.key(KeyCode::F(6));
    local.draw();
    assert_eq!(local.app.layout.tabs.len(), 4);
    local.key(KeyCode::Tab);
    local.draw();
    let active = |h: &Harness, slot: usize| {
        let r = h.app.layout.tabs[slot].0;
        let buf = h.terminal.backend().buffer();
        buf[(r.x, r.y)].modifier.contains(Modifier::BOLD)
            && buf[(r.x, r.y)].fg == theme::current().accent_brand
            && buf[(r.x, r.y + 1)].symbol() == crate::tui::glyphs::choose("─", "-")
    };
    // 槽 1 为计划（Plan），按 Tab 从槽 0（轮次）切至槽 1。
    assert!(active(&local, 1));
    let git = local
        .app
        .layout
        .tabs
        .iter()
        .find(|(_, index)| *index == 4)
        .unwrap()
        .0;
    click(&mut local, git);
    local.draw();
    assert!(active(&local, 2));
    let quota = local
        .app
        .layout
        .tabs
        .iter()
        .find(|(_, index)| *index == 2)
        .unwrap()
        .0;
    click(&mut local, quota);
    local.draw();
    assert!(active(&local, 3));
    let mut dsh = harness_dsh("appearance-dsh-tabs", 100, 30);
    dsh.key(KeyCode::F(6));
    dsh.key(KeyCode::Tab);
    dsh.draw();
    assert_eq!(
        dsh.app
            .layout
            .tabs
            .iter()
            .map(|(_, index)| *index)
            .collect::<Vec<_>>(),
        [0, 9, 8]
    );
    assert!(active(&dsh, 1));
    let usage = dsh.app.layout.tabs[2].0;
    click(&mut dsh, usage);
    dsh.draw();
    assert!(active(&dsh, 2));
}

#[test]
fn new_question_stays_at_the_top_and_leaves_the_tail_blank() {
    let mut h = rounds("page-flip", 1, 80);
    h.app.conversation.push_user("fresh question".into());
    h.app.pin_latest_question();
    h.draw();
    let question = question_row(&mut h);
    let visible = h.app.conversation_visible_rows();
    assert_eq!(h.app.conversation_start, question);
    assert!(
        question + visible > h.app.conversation_rows,
        "a short new turn must not fill the viewport"
    );
    let area = h.app.conversation_area;
    let bottom = picker_row_text(
        h.terminal.backend().buffer(),
        area.y + area.height - 1,
        area.x,
        area.right().saturating_sub(1),
    );
    assert!(
        bottom.trim().is_empty(),
        "the viewport tail stays blank: {bottom:?}"
    );

    h.app.conversation.push_assistant_for_test("still short");
    h.app.conversation_scroll_from_bottom = 0;
    h.draw();
    let short = question_row(&mut h);
    assert_eq!(h.app.conversation_start, short);

    h.app
        .conversation
        .push_assistant_for_test(&"line\n".repeat(80));
    h.app.conversation_scroll_from_bottom = 0;
    h.draw();
    let held = question_row(&mut h);
    assert_eq!(h.app.conversation_start, held);
    assert!(h.app.conversation_scroll_from_bottom > 0);

    h.app.jump_to_latest();
    h.draw();
    let max_start = h
        .app
        .conversation_rows
        .saturating_sub(h.app.conversation_visible_rows());
    assert_eq!(h.app.conversation_start, max_start);
    assert!(h.app.conversation_start > held);
}

#[test]
fn scrolling_releases_the_pinned_question() {
    let mut h = rounds("page-flip-scroll", 1, 80);
    h.app.conversation.push_user("fresh question".into());
    h.app.pin_latest_question();
    h.draw();
    let pinned = h.app.conversation_start;
    h.app.scroll_up(1);
    h.draw();
    assert!(h.app.conversation_start < pinned);
}

fn sticky_clock(h: &Harness, hours: u64, minutes: u64, seconds: u64) -> String {
    use clat_core::client_ports::presentation::UiMessage;
    let part = |key, count| {
        h.app
            .locale
            .render(&UiMessage::new(key).arg("count", count))
    };
    format!(
        "{} {} {}",
        part("round.clock_hours", hours),
        part("round.clock_minutes", minutes),
        part("round.clock_seconds", seconds)
    )
}

fn question_row(h: &mut Harness) -> usize {
    let id = h.app.conversation.last_user_identity().expect("question");
    h.app
        .conversation
        .user_row(id, h.app.card_visibility)
        .expect("row")
}

fn harness_with_folded_tool_round(tag: &str) -> Harness {
    let mut h = Harness::trusted(tag, 100, 28);
    h.app.conversation.set_rounds_context(false);
    h.app.conversation.push_user("check CI".into());
    h.app.conversation.begin_live_round();
    for (id, cmd, out) in [("c1", "echo one", "one"), ("c2", "echo two", "two")] {
        h.app
            .conversation
            .open_tool_card(id.into(), "run_command".into(), json!({"command": cmd}));
        h.app.conversation.settle_tool_card(
            id,
            CardState::Settled {
                output: json!(out),
                is_error: false,
            },
        );
    }
    h.app.conversation.push_assistant_for_test("all green");
    h.app.conversation.finish_live_round();
    h.draw();
    h
}

fn click_left_and_draw(h: &mut Harness, column: u16, row: u16) {
    for kind in [
        MouseEventKind::Down(MouseButton::Left),
        MouseEventKind::Up(MouseButton::Left),
    ] {
        h.event(UiEvent::Terminal(Event::Mouse(MouseEvent {
            kind,
            column,
            row,
            modifiers: KeyModifiers::NONE,
        })));
    }
    h.draw();
}

#[test]
fn round_fold_toggle_brackets_wrap_expanded_steps_outside_transcript() {
    let mut h = harness_with_folded_tool_round("round-fold-outer-brackets");
    let fold_hit = h
        .app
        .layout
        .block_hits
        .iter()
        .find(|(key, _)| key & 1 == 1)
        .copied()
        .expect("round fold hit");
    let click_x = h.app.conversation_area.x + 1;
    let fold_y = fold_hit.1.y;
    let left_col = fold_hit.1.x - 1;
    let right_col = fold_hit.1.right();

    // 第一次点击：展开整轮过程，外侧括号必须从 - 摘要行一直包住展开的工具步骤，且位于正文外侧。
    click_left_and_draw(&mut h, click_x, fold_y);
    let expanded_span = h
        .app
        .conversation
        .focused_outline_span(fold_hit.0, h.app.card_visibility)
        .expect("expanded outline span");
    assert!(
        expanded_span.end - expanded_span.start >= 3,
        "expanded fold brackets must span multiple rows: {expanded_span:?}"
    );
    let expanded_bottom = fold_y + (expanded_span.end - expanded_span.start - 1) as u16;
    let buf = h.terminal.backend().buffer();
    assert_eq!(buf[(left_col, fold_y)].symbol(), glyphs::choose("╭", "+"));
    assert_eq!(buf[(right_col, fold_y)].symbol(), glyphs::choose("╮", "+"));
    assert_eq!(
        buf[(left_col, expanded_bottom)].symbol(),
        glyphs::choose("╰", "+")
    );
    assert_eq!(
        buf[(right_col, expanded_bottom)].symbol(),
        glyphs::choose("╯", "+")
    );

    // 最终回答行不在展开过程括号内。
    let answer_y = (fold_y..h.app.conversation_area.bottom())
        .find(|&y| {
            picker_row_text(
                buf,
                y,
                h.app.conversation_area.x,
                h.app.conversation_area.right(),
            )
            .contains("all green")
        })
        .expect("final answer row");
    assert!(
        expanded_bottom < answer_y,
        "final answer row {answer_y} must remain outside expanded fold bracket bottom {expanded_bottom}"
    );

    // 第二次点击：收缩回 1 行摘要，外侧括号必须收敛为完整对称的 ( ... )，而非残缺 ╰/╯。
    click_left_and_draw(&mut h, click_x, fold_y);
    let buf = h.terminal.backend().buffer();
    assert_eq!(buf[(left_col, fold_y)].symbol(), "(");
    assert_eq!(buf[(right_col, fold_y)].symbol(), ")");
}
