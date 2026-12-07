#![cfg(unix)]

#[path = "common/tui_dsh_performance.rs"]
mod dsh;
#[path = "common/tui_pty.rs"]
mod tui_pty;

use clat_core::application::{BootstrapApplication, ProjectAuthorization};
use clat_core::{ModelConfig, Project, ProviderCredentials};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::process::Command;
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};
use tui_pty::screen::Screen;
use tui_pty::{Fixture, OutputChunk, PtySession};

const COLS: u16 = 144;
const ROWS: u16 = 34;
const END_FRAME: &[u8] = b"\x1b[?2026l";
const WHEEL_UP: &[u8] = b"\x1b[<64;20;12M";
const WHEEL_DOWN: &[u8] = b"\x1b[<65;20;12M";
const F6: &[u8] = b"\x1b[17~";
const ESC: &[u8] = b"\x1b";

struct Frames {
    receiver: Receiver<OutputChunk>,
    pending: Vec<u8>,
    received: Instant,
    parser: vte::Parser,
    screen: Screen,
}

impl Frames {
    fn new(receiver: Receiver<OutputChunk>) -> Self {
        Self {
            receiver,
            pending: Vec::new(),
            received: Instant::now(),
            parser: vte::Parser::new(),
            screen: Screen::new(COLS, ROWS),
        }
    }

    fn read_matching_frame(
        &mut self,
        label: &str,
        matches: impl Fn(&Screen) -> bool,
    ) -> (Instant, usize) {
        let deadline = Instant::now() + tui_pty::BOOT_WAIT;
        loop {
            assert!(Instant::now() < deadline, "{label}: no matching frame");
            if let Some(index) = tui_pty::find(&self.pending, END_FRAME) {
                let end = index + END_FRAME.len();
                self.parser.advance(&mut self.screen, &self.pending[..end]);
                self.pending.drain(..end);
                if matches(&self.screen) {
                    return (self.received, end);
                }
                continue;
            }
            let (received, bytes) = self
                .receiver
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .unwrap_or_else(|error| {
                    let rows: Vec<_> = (0..ROWS as usize).map(|y| self.screen.row(y)).collect();
                    panic!("{label}: {error}\n{}", rows.join("\n"))
                });
            self.received = received;
            self.pending.extend_from_slice(&bytes);
        }
    }

    fn input(
        &mut self,
        session: &PtySession,
        bytes: &[u8],
        label: &str,
        matches: impl Fn(&Screen) -> bool,
    ) -> Sample {
        let sent = Instant::now();
        session.send_bytes(bytes);
        let (receipt, bytes) = self.read_matching_frame(label, matches);
        assert!(receipt >= sent, "matched a frame before input: {label}");
        Sample {
            time: receipt - sent,
            bytes,
        }
    }
}

struct Sample {
    time: Duration,
    bytes: usize,
}

fn report(case: &str, samples: &[Sample]) {
    let mut times: Vec<_> = samples
        .iter()
        .map(|s| s.time.as_secs_f64() * 1_000.0)
        .collect();
    times.sort_by(f64::total_cmp);
    let percentile = |p: usize| times[(times.len() * p).div_ceil(100) - 1];
    let average_bytes = samples.iter().map(|s| s.bytes).sum::<usize>() / samples.len();
    println!(
        "{case}, n={}, p50={:.3}, p95={:.3}, p99={:.3}, max={:.3}, bytes/frame={average_bytes}",
        times.len(),
        percentile(50),
        percentile(95),
        percentile(99),
        percentile(100)
    );
    for sample in samples {
        println!(
            "sample,{case},{:.3},{}",
            sample.time.as_secs_f64() * 1_000.0,
            sample.bytes
        );
    }
}

fn position(screen: &Screen) -> Vec<(usize, String)> {
    (3..ROWS as usize - 5)
        .filter_map(|row| {
            let text = screen.row(row);
            let start = text.find("answer-").or_else(|| text.find("code-"))?;
            let marker = text.get(
                start
                    ..start
                        + if text[start..].starts_with("code") {
                            10
                        } else {
                            12
                        },
            )?;
            Some((row, marker.to_owned()))
        })
        .collect()
}

fn scroll(
    session: &PtySession,
    frames: &mut Frames,
    count: usize,
    interval: Duration,
) -> Vec<Sample> {
    (0..count)
        .map(|index| {
            let previous = position(&frames.screen);
            let wheel = if index % 12 < 6 { WHEEL_UP } else { WHEEL_DOWN };
            let began = Instant::now();
            let sample = frames.input(
                session,
                wheel,
                "scroll changes visible historical rows",
                |screen| {
                    let current = position(screen);
                    !current.is_empty() && current != previous
                },
            );
            std::thread::sleep(interval.saturating_sub(began.elapsed()));
            sample
        })
        .collect()
}

fn dock_open(screen: &Screen) -> bool {
    screen
        .find("Conversation turns")
        .is_some_and(|(x, y)| x >= 73 && y == 0)
        || screen
            .row(1)
            .chars()
            .skip(73)
            .collect::<String>()
            .contains("Turns  ")
}

fn rounds_readable(screen: &Screen) -> bool {
    (2..24).any(|row| {
        screen
            .row(row)
            .chars()
            .skip(73)
            .collect::<String>()
            .contains("question-")
    })
}

struct BenchmarkHost(std::process::Child);

impl Drop for BenchmarkHost {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let deadline = Instant::now() + tui_pty::EXIT_WAIT;
        while matches!(self.0.try_wait(), Ok(None)) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

impl BenchmarkHost {
    fn start(binary: &Path, fixture: &Fixture) -> Self {
        let child = Command::new(binary)
            .args(["serve", "--port", "0", "--no-open"])
            .current_dir(&fixture.project)
            .env("HOME", &fixture.home)
            .env("USERPROFILE", &fixture.home)
            .env("XDG_CONFIG_HOME", fixture.home.join(".config"))
            .env("XDG_DATA_HOME", fixture.home.join(".local/share"))
            .env("CI", "1")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .spawn()
            .expect("spawn isolated benchmark Host");
        let mut host = Self(child);
        let endpoint = fixture.home.join(".clat/host-endpoint.json");
        let deadline = Instant::now() + tui_pty::BOOT_WAIT;
        while !endpoint.is_file() {
            assert!(
                Instant::now() < deadline,
                "isolated Host didn't publish its endpoint"
            );
            assert!(host.0.try_wait().unwrap().is_none(), "isolated Host exited");
            std::thread::sleep(Duration::from_millis(10));
        }
        host
    }
}

fn fixture(endpoint: &str, turns: usize) -> Fixture {
    let fixture = Fixture::new();
    let root = fixture.home.join(".clat");
    let mut app = BootstrapApplication::open(Project::new(&fixture.project), root.clone())
        .unwrap()
        .with_permission_modes()
        .authorize_and_mount(ProjectAuthorization::grant())
        .unwrap();
    let config = ModelConfig {
        endpoint: endpoint.into(),
        model: "local-benchmark".into(),
        ..ModelConfig::default()
    };
    let mut credentials = ProviderCredentials::for_protocol(config.protocol);
    credentials.set_value(0, "local-only".into());
    app.save_model_state(&config, &credentials).unwrap();
    clat_core::test_support::seed_tui_history(&mut app, &root, &fixture.project, turns);
    app.close().unwrap();
    fixture
}

fn run_fixture(binary: &Path, turns: usize, count: usize, host: bool, stream_bytes: usize) {
    let (endpoint, start_chunks) = start_provider(stream_bytes, count, ProviderWire::Chat);
    let fixture = fixture(&endpoint, turns);
    let _host = host.then(|| BenchmarkHost::start(binary, &fixture));
    let (sender, receiver) = mpsc::channel();
    let mut command = Command::new(binary);
    command.env_remove("TMUX");
    command
        .env_remove("HTTP_PROXY")
        .env_remove("HTTPS_PROXY")
        .env_remove("ALL_PROXY");
    if !host {
        command.arg("standalone");
    } else {
        command
            .env("CARGO", env!("CARGO"))
            .env("CARGO_MANIFEST_DIR", env!("CARGO_MANIFEST_DIR"));
    }
    let (mut session, _slave) = tui_pty::spawn_pty(
        &mut command,
        &fixture.home,
        &fixture.project,
        COLS,
        ROWS,
        Some(sender),
    );
    let case = format!("{}-{turns}", if host { "host" } else { "standalone" });
    measure_fixture(
        &mut session,
        receiver,
        turns,
        count,
        &case,
        start_chunks,
        b"\x03",
    );
}

fn measure_fixture(
    session: &mut PtySession,
    receiver: Receiver<OutputChunk>,
    turns: usize,
    count: usize,
    case: &str,
    start_chunks: mpsc::Sender<()>,
    quit: &[u8],
) {
    let mut frames = Frames::new(receiver);
    let last = format!("answer-{turns:05}");
    frames.read_matching_frame("history opened at newest turn", |screen| {
        screen.find(&last).is_some()
    });
    load_all_history(session, &mut frames, turns, case);
    report(
        &format!("{case}-static"),
        &scroll(session, &mut frames, count, Duration::ZERO),
    );
    let sent = Instant::now();
    session.send_bytes(F6);
    let (opened, bytes) = frames.read_matching_frame("first open", dock_open);
    report(
        &format!("{case}-f6-open"),
        &[Sample {
            time: opened - sent,
            bytes,
        }],
    );
    let (readable, bytes) = if rounds_readable(&frames.screen) {
        (opened, bytes)
    } else {
        frames.read_matching_frame("turn list readable", rounds_readable)
    };
    report(
        &format!("{case}-f6-content"),
        &[Sample {
            time: readable - sent,
            bytes,
        }],
    );
    report(
        &format!("{case}-f6-scroll"),
        &scroll(session, &mut frames, count, Duration::ZERO),
    );
    let close = frames.input(session, ESC, "F6 panel closed", |screen| !dock_open(screen));
    report(&format!("{case}-f6-close"), &[close]);
    let hot = frames.input(session, F6, "warm open", dock_open);
    report(&format!("{case}-f6-hot"), &[hot]);
    frames.input(session, ESC, "warm close", |screen| !dock_open(screen));
    if std::env::var_os("CLAT_TUI_BENCH_REPLAY_ONLY").is_none() {
        measure_stream(session, &mut frames, count, turns, case, start_chunks);
    }
    session.send_bytes(quit);
    assert!(
        session
            .wait_exit(tui_pty::EXIT_WAIT)
            .expect("quit")
            .success()
    );
}

fn mouse_down((x, y): (usize, usize)) -> Vec<u8> {
    format!("\x1b[<0;{};{}M\x1b[<0;{};{}m", x + 1, y + 1, x + 1, y + 1).into_bytes()
}

fn load_all_history(session: &PtySession, frames: &mut Frames, turns: usize, case: &str) {
    let first = "answer-00001";
    let mut first_page = None;
    for page in 0..turns * 2 {
        if frames.screen.find(first).is_some() {
            break;
        }
        let previous = position(&frames.screen);
        let bytes = match frames.screen.find("▲").filter(|_| page % 2 == 0) {
            Some(cue) => mouse_down(cue),
            None => b"\x1b[5~".to_vec(),
        };
        let sent = Instant::now();
        session.send_bytes(&bytes);
        let (receipt, bytes) = frames.read_matching_frame("load older history", |_| true);
        if position(&frames.screen) != previous && receipt >= sent && first_page.is_none() {
            first_page = Some(Sample {
                time: receipt - sent,
                bytes,
            });
        }
    }
    assert!(
        frames.screen.find(first).is_some(),
        "all {turns} rounds loaded"
    );
    if let Some(sample) = first_page {
        report(&format!("{case}-first-earlier-viewport"), &[sample]);
    }
    let last = format!("answer-{turns:05}");
    let cue = frames.screen.find("▼").expect("jump to latest cue");
    frames.input(
        session,
        &mouse_down(cue),
        "back to latest round",
        |screen| screen.find(&last).is_some(),
    );
}

fn measure_stream(
    session: &PtySession,
    frames: &mut Frames,
    count: usize,
    turns: usize,
    case: &str,
    start_chunks: mpsc::Sender<()>,
) {
    frames.input(session, b"benchmark stream\r", "stream starts", |screen| {
        screen.find("stream-start").is_some()
    });
    for _ in 0..(turns / 4).clamp(1, 140) {
        let previous = transcript_rows(&frames.screen);
        frames.input(
            session,
            b"\x1b[5~",
            "read earlier history before stream load",
            |screen| transcript_rows(screen) != previous,
        );
    }
    assert!(
        !position(&frames.screen).is_empty(),
        "scroll reaches history before release"
    );
    start_chunks.send(()).expect("release benchmark stream");
    let samples = scroll(session, frames, count, Duration::from_millis(20));
    report(&format!("{case}-stream-scroll"), &samples);
    let cue = frames.screen.find("▼").expect("jump to latest stream cue");
    session.send_bytes(&mouse_down(cue));
    frames.read_matching_frame("complete streamed reply", |screen| {
        screen.find("stream-finished").is_some() && screen.find("completed").is_some()
    });
}

fn transcript_rows(screen: &Screen) -> Vec<String> {
    (3..ROWS as usize - 8).map(|row| screen.row(row)).collect()
}

#[derive(Clone, Copy)]
enum ProviderWire {
    Chat,
    Messages,
}

fn start_provider(total: usize, count: usize, wire: ProviderWire) -> (String, mpsc::Sender<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    let (start, chunks) = mpsc::channel();
    std::thread::spawn(move || {
        if let Ok((mut stream, _)) = listener.accept() {
            serve(&mut stream, total, count, chunks, wire).expect("local benchmark provider");
        }
    });
    (endpoint, start)
}

fn serve(
    stream: &mut TcpStream,
    total: usize,
    count: usize,
    chunks: Receiver<()>,
    wire: ProviderWire,
) -> std::io::Result<()> {
    stream.set_read_timeout(Some(tui_pty::BOOT_WAIT))?;
    let mut reader = BufReader::new(&mut *stream);
    let mut body_len = 0;
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line)? == 0 {
            return Ok(());
        }
        if line == "\r\n" {
            break;
        }
        if let Some(size) = line.to_ascii_lowercase().strip_prefix("content-length:") {
            body_len = size.trim().parse().expect("Content-Length");
        }
    }
    std::io::copy(&mut reader.take(body_len), &mut std::io::sink())?;
    stream.set_nodelay(true)?;
    stream.write_all(
        b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n",
    )?;
    if matches!(wire, ProviderWire::Messages) {
        dsh::begin_reply(stream)?;
    }
    send_provider_text(stream, "stream-start\n\n", wire, false)?;
    if chunks.recv_timeout(tui_pty::BOOT_WAIT).is_err() {
        return Ok(());
    }
    let paragraph = "A streamed paragraph with 中文, **emphasis**, and [a link](https://example.test/live).\n\n";
    let chunk = paragraph.repeat(total.div_ceil(paragraph.len() * count));
    for _ in 0..count {
        std::thread::sleep(Duration::from_millis(20));
        send_provider_text(stream, &chunk, wire, false)?;
    }
    send_provider_text(stream, "stream-finished", wire, true)
}

fn send_provider_text(
    stream: &mut TcpStream,
    text: &str,
    wire: ProviderWire,
    finish: bool,
) -> std::io::Result<()> {
    match wire {
        ProviderWire::Messages => dsh::send_text(stream, text, finish),
        ProviderWire::Chat => {
            send_delta(stream, text, finish.then_some("stop"))?;
            if finish {
                stream.write_all(b"data: [DONE]\n\n")?;
            }
            Ok(())
        }
    }
}

fn send_delta(stream: &mut TcpStream, text: &str, finish: Option<&str>) -> std::io::Result<()> {
    let item = serde_json::json!({"choices":[{"index":0,"delta":{"content":text},"finish_reason":finish}]});
    write!(stream, "data: {item}\n\n")?;
    stream.flush()
}

#[test]
#[ignore = "run on a quiet machine with CLAT_TUI_BENCH_BIN and --ignored --nocapture"]
fn measure_tui_performance() {
    let binary = std::env::var_os("CLAT_TUI_BENCH_BIN")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| env!("CARGO_BIN_EXE_clat").into());
    let binary = binary.canonicalize().unwrap();
    let env_usize = |key, fallback| {
        std::env::var(key)
            .ok()
            .map(|v| v.parse().unwrap())
            .unwrap_or(fallback)
    };
    let repeats = env_usize("CLAT_TUI_BENCH_REPEATS", 5);
    let count = env_usize("CLAT_TUI_BENCH_WHEELS", 48);
    let host = std::env::var_os("CLAT_TUI_BENCH_HOST").is_some();
    let requested_turns = env_usize("CLAT_TUI_BENCH_TURNS", 0);
    let scenarios = if requested_turns == 0 {
        vec![400, 4_000]
    } else {
        vec![requested_turns]
    };
    for turns in scenarios {
        for _ in 0..repeats {
            let run = if std::env::var_os("CLAT_TUI_BENCH_DSH_BIN").is_some() {
                dsh::run_fixture
            } else {
                run_fixture
            };
            run(
                &binary,
                turns,
                count,
                host,
                if turns <= 400 { 32_768 } else { 327_680 },
            );
        }
    }
}
