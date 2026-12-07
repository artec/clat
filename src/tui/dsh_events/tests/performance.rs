use super::*;
use crossterm::event::{MouseEvent, MouseEventKind};
use ratatui::{Terminal, backend::TestBackend};
use std::time::Duration;

const SESSION: &str = "session-test";

#[test]
fn dsh_long_history_keeps_its_anchor_through_f6_and_live_output() {
    for turns in [400, 4_000] {
        let (mut app, requests) = dsh_app();
        app.dsh.as_mut().unwrap().era = crate::dsh::client::DshEra::Typert;
        let start = Instant::now();
        load_history(&mut app, turns);
        let mut terminal = Terminal::new(TestBackend::new(144, 34)).unwrap();
        draw(&mut app, &mut terminal);
        assert_eq!(
            app.conversation.turn_anchors(app.card_visibility).len(),
            turns as usize
        );
        let history = start.elapsed();

        app.scroll_up(20);
        draw(&mut app, &mut terminal);
        let original = visible_anchor(&app);
        let start = Instant::now();
        press(&mut app, KeyCode::F(6));
        draw(&mut app, &mut terminal);
        assert!(app.workbench_docked());
        let opened = start.elapsed();
        app.prepare_workbench_rounds();
        draw(&mut app, &mut terminal);
        let rounds_ready = start.elapsed();
        assert_eq!(visible_anchor(&app), original);
        terminal.backend_mut().resize(132, 34);
        draw(&mut app, &mut terminal);
        assert!(app.workbench_docked());
        assert_eq!(visible_anchor(&app), original);

        let mut samples = exercise_stream(&mut app, &mut terminal, turns);
        samples.sort_unstable();
        let reading = visible_anchor(&app);
        let start = Instant::now();
        press(&mut app, KeyCode::Esc);
        draw(&mut app, &mut terminal);
        let closed = start.elapsed();
        assert!(!app.workbench_docked() && !app.workbench_is_modal());
        assert_eq!(visible_anchor(&app), reading);
        assert!(
            app.input.text().is_empty(),
            "wheel traffic never enters the composer"
        );
        app.jump_to_latest();
        draw(&mut app, &mut terminal);
        assert_eq!(app.conversation_scroll_from_bottom, 0);
        assert!(
            terminal
                .backend()
                .buffer()
                .content
                .iter()
                .any(|cell| cell.symbol() == "終"),
            "jump to latest displays the last committed DSH text: area={:?}, start={}, rows={}\n{}",
            app.conversation_area,
            app.conversation_start,
            app.conversation_rows,
            terminal.backend()
        );
        assert!(
            requests.try_recv().is_err(),
            "loaded history needs no extra request"
        );
        eprintln!(
            "DSH {turns} turns: history={history:?} f6={opened:?} rounds={rounds_ready:?} esc={closed:?} stream p95={:?} max={:?}",
            samples[(samples.len() * 95).div_ceil(100) - 1],
            samples.last().unwrap()
        );
    }
}

fn load_history(app: &mut App, turns: u64) {
    let mut events = Vec::new();
    for turn in 1..=turns {
        let seq = (turn - 1) * 4;
        events.extend([
            session_event("turn/start", seq, json!({"turn": turn})),
            surface("user/message", seq + 1, text_content(&format!("question-{turn:05}"))),
            assistant_message(seq + 2, turn, &format!(
                    "answer-{turn:05} 中文\n\n- [fixture](https://example.invalid)\n\n```text\ncode-{turn:05}\n```"
            )),
            session_event("turn/end", seq + 3, json!({"turn":turn,"reason":{"kind":"completed"}})),
        ]);
    }
    event(
        app,
        DshEvent::Reply(TaskReply::History {
            session: SESSION.into(),
            events,
            first_seq: Some(0),
            has_more: false,
        }),
    );
}

fn exercise_stream(
    app: &mut App,
    terminal: &mut Terminal<TestBackend>,
    turns: u64,
) -> Vec<Duration> {
    let attempt = "benchmark-reply";
    let initial = visible_anchor(app);
    let base = turns * 4;
    journal(
        app,
        session_event("turn/start", base, json!({"turn":turns + 1})),
    );
    journal(
        app,
        surface("user/message", base + 1, text_content("new question")),
    );
    stream(
        app,
        AssistantStream::Start {
            attempt_id: attempt.into(),
        },
    );
    let line = "a new streamed line 中文\n";
    let bytes: usize = if turns == 400 { 32 * 1024 } else { 320 * 1024 };
    let fragment = line.repeat(bytes.div_ceil(line.len() * 48));
    let mut text = String::new();
    let mut samples = Vec::new();
    let mut slowest = (0, Duration::ZERO, Duration::ZERO);
    for index in 0..48 {
        let before = visible_anchor(app);
        let start = Instant::now();
        stream(
            app,
            AssistantStream::Chunk {
                attempt_id: attempt.into(),
                index,
                chunk: json!({"type":"text-delta", "text":fragment}),
            },
        );
        let dispatch = start.elapsed();
        draw(app, terminal);
        let elapsed = start.elapsed();
        if elapsed > slowest.1 {
            slowest = (index, elapsed, dispatch);
        }
        samples.push(elapsed);
        assert_eq!(visible_anchor(app), before);
        text.push_str(&fragment);
        if index == 15 || index == 31 {
            let kind = if index == 15 {
                MouseEventKind::ScrollUp
            } else {
                MouseEventKind::ScrollDown
            };
            wheel(app, kind);
            draw(app, terminal);
            assert_ne!(
                visible_anchor(app),
                before,
                "scroll moves while DSH is responding"
            );
        }
    }
    text.push_str("終");
    settle_stream(app, attempt, turns + 1, base + 2, &text);
    draw(app, terminal);
    assert_eq!(
        visible_anchor(app),
        initial,
        "committing the reply preserves the earlier row"
    );
    eprintln!(
        "DSH {turns} turns slowest chunk: index={} total={:?} dispatch={:?}",
        slowest.0, slowest.1, slowest.2
    );
    samples
}

fn settle_stream(app: &mut App, attempt: &str, turn: u64, seq: u64, text: &str) {
    stream(
        app,
        AssistantStream::End {
            attempt_id: attempt.into(),
            outcome: crate::dsh::frames::AssistantOutcome::Committed { seq },
        },
    );
    journal(app, assistant_message(seq, turn, text));
    journal(
        app,
        session_event(
            "turn/end",
            seq + 1,
            json!({"turn":turn, "reason":{"kind":"completed"}}),
        ),
    );
}

fn wheel(app: &mut App, kind: MouseEventKind) {
    app.handle_ui_event(UiEvent::Terminal(Event::Mouse(MouseEvent {
        kind,
        column: 20,
        row: 12,
        modifiers: KeyModifiers::NONE,
    })));
}

fn journal(app: &mut App, event: SessionEvent) {
    frame(
        app,
        DshFrame::SessionEvent {
            session_id: SESSION.into(),
            event,
        },
    );
}

fn stream(app: &mut App, item: AssistantStream) {
    frame(
        app,
        DshFrame::AssistantStream {
            session_id: SESSION.into(),
            frame: item,
        },
    );
}

fn visible_anchor(app: &App) -> Option<(u64, usize)> {
    app.conversation
        .row_anchor(app.conversation_start, app.card_visibility)
}

fn draw(app: &mut App, terminal: &mut Terminal<TestBackend>) {
    terminal.draw(|frame| app.draw(frame)).unwrap();
}

fn press(app: &mut App, code: KeyCode) {
    app.handle_ui_event(UiEvent::Terminal(Event::Key(code.into())));
}

fn text_content(text: &str) -> Value {
    json!({"content":[{"type":"text", "text":text}]})
}

fn assistant_message(seq: u64, turn: u64, text: &str) -> SessionEvent {
    surface(
        "assistant/message",
        seq,
        json!({
            "turn": turn, "step": 1,
            "message": {
                "role": "assistant",
                "content": [{"type": "text", "text": text}],
                "source": {"provider": "deepseek", "model": "test-model"}
            }
        }),
    )
}

#[test]
fn dsh_reconnect_keeps_loaded_history_when_missing_more_than_a_page() {
    let (mut app, requests) = dsh_app();
    app.dsh.as_mut().unwrap().era = crate::dsh::client::DshEra::Typert;
    load_history(&mut app, 400);
    let mut terminal = Terminal::new(TestBackend::new(144, 34)).unwrap();
    draw(&mut app, &mut terminal);
    app.scroll_up(300);
    app.input.insert_str("keep draft");
    draw(&mut app, &mut terminal);
    let anchor = visible_anchor(&app);

    frame(
        &mut app,
        DshFrame::Subscribed {
            session_id: SESSION.into(),
            last_seq: 1_704,
        },
    );
    let request = requests.try_recv().unwrap();
    let DshTask::CatchUpHistory {
        session,
        generation,
        after: 1_599,
    } = request
    else {
        panic!("expected catch-up from the previous cursor: {request:?}");
    };
    let events = (1_600..=1_704)
        .map(|seq| surface("user/message", seq, text_content(&format!("offline-{seq}"))))
        .collect();
    app.handle_dsh_reply(TaskReply::CatchUpHistory {
        session,
        generation,
        result: Ok(HistoryPage {
            events,
            first_seq: Some(1_600),
            has_more: true,
        }),
    });
    draw(&mut app, &mut terminal);
    assert_eq!(visible_anchor(&app), anchor);
    assert_eq!(app.input.text(), "keep draft");
    assert!(
        !app.conversation_has_more,
        "catch-up preserves the earlier history cursor"
    );
}
