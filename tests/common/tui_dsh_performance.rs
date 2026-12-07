use super::*;
use serde_json::{Value, json};
use std::process::Stdio;

pub(super) fn run_fixture(binary: &Path, turns: usize, count: usize, _: bool, stream_bytes: usize) {
    let fixture = Fixture::new();
    let root = fixture.home.join(".dsh");
    let (endpoint, start_chunks) =
        start_provider(stream_bytes, count, super::ProviderWire::Messages);
    clat_core::test_support::seed_dsh_tui_journal(&root, &fixture.project, turns);
    let (_host, url) = start_host(&fixture, &root, &endpoint);
    let (sender, receiver) = mpsc::channel();
    let mut command = Command::new(binary);
    command.args(["dsh", "--url", &url]).env_remove("TMUX");
    let (mut session, _slave) = tui_pty::spawn_pty(
        &mut command,
        &fixture.home,
        &fixture.project,
        COLS,
        ROWS,
        Some(sender),
    );
    measure_fixture(
        &mut session,
        receiver,
        turns,
        count,
        &format!("dsh-{turns}"),
        start_chunks,
        b"/exit\r",
    );
}

fn start_host(fixture: &Fixture, root: &Path, provider: &str) -> (BenchmarkHost, String) {
    let binary = std::env::var_os("CLAT_TUI_BENCH_DSH_BIN").unwrap();
    let child = Command::new(binary)
        .args(["web", "--no-open", "--port", "0"])
        .current_dir(&fixture.project)
        .env("HOME", &fixture.home)
        .env("DSH_HOME", root)
        .env("DSH_AGENTS_HOME", root.join("agents"))
        .env("DSH_TELEMETRY_DISABLED", "1")
        .env("DEEPSEEK_API_KEY", "local-only")
        .env("DEEPSEEK_BASE_URL", provider)
        .stdout(Stdio::piped())
        .stdin(Stdio::null())
        .spawn()
        .expect("spawn isolated DSH");
    let mut host = BenchmarkHost(child);
    let stdout = host.0.stdout.take().expect("DSH readiness output");
    let (sender, receiver) = mpsc::channel();
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            if let Some(url) = line
                .split_whitespace()
                .find(|word| word.starts_with("http://127.0.0.1:") && word.contains("?token="))
            {
                let _ = sender.send(url.to_owned());
                break;
            }
        }
    });
    let url = receiver
        .recv_timeout(tui_pty::BOOT_WAIT)
        .expect("DSH readiness URL");
    (host, url)
}

pub(super) fn begin_reply(stream: &mut TcpStream) -> std::io::Result<()> {
    event(
        stream,
        json!({"type":"message_start","message":{
            "id":"benchmark","model":"deepseek-v4-flash","usage":{"input_tokens":12,"output_tokens":0}
        }}),
    )?;
    event(
        stream,
        json!({"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}}),
    )
}

pub(super) fn send_text(stream: &mut TcpStream, text: &str, finish: bool) -> std::io::Result<()> {
    event(
        stream,
        json!({"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":text}}),
    )?;
    if finish {
        event(stream, json!({"type":"content_block_stop","index":0}))?;
        event(
            stream,
            json!({"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"output_tokens":16}}),
        )?;
        event(stream, json!({"type":"message_stop"}))?;
    }
    Ok(())
}

fn event(stream: &mut TcpStream, value: Value) -> std::io::Result<()> {
    write!(stream, "data: {value}\n\n")?;
    stream.flush()
}
