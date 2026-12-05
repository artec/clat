//! 把 TUI 的运行状态告诉终端。
//!
//! iTerm2 的 Session Status（标签副标题、色点、Session Status 工具和 Cockpit）
//! 读 `OSC 21337`。关键字固定为英文 `working` / `waiting` / `idle`，与 iTerm2
//! 自带的 Claude 集成一致，这样默认优先级才会把等待排在工作前面。
//! 说明文字走界面语言，放在 `detail`，不替代关键字。
//!
//! 同一状态另发程序状态协议 `OSC 7501`，供 iTerm2、kitty 和其他识别该协议的
//! 终端使用。tmux 与 screen 不转发 iTerm2 私有序列，那种会话只发 `OSC 7501`。
//!
//! 标签主标题不是状态。iTerm2 的会话名（默认即标签标题）来自图标名，
//! 由 `OSC 0` 或 `OSC 1` 更新；只发 `OSC 2` 只会改窗口标题，标签仍显示
//! 前台进程名，例如 `cargo (clat)`。回合进行中，标题前部带与状态行相同的
//! 旋转字符和阶段文案，例如 `⠋ Thinking… - 会话标题`。
use std::cell::RefCell;
use std::io::{IsTerminal, Write};

use base64::Engine;
use clat_core::client_ports::presentation::LocaleContext;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Activity {
    Idle,
    Working,
    Waiting(WaitKind),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum WaitKind {
    Permission,
    Trust,
    Question,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Signals {
    pub trust: bool,
    pub permission: bool,
    pub question: bool,
    pub working: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Host {
    pub iterm: bool,
    pub multiplexed: bool,
}

const DETAIL_CHARS: usize = 160;
const TITLE_CHARS: usize = 120;

struct Reported {
    activity: Option<(Activity, String)>,
    title: Option<String>,
}

impl Reported {
    const fn empty() -> Self {
        Self {
            activity: None,
            title: None,
        }
    }
}

thread_local! {
    static LAST: RefCell<Reported> = const { RefCell::new(Reported::empty()) };
}

pub(super) fn activity(signals: Signals) -> Activity {
    if signals.trust {
        Activity::Waiting(WaitKind::Trust)
    } else if signals.permission {
        Activity::Waiting(WaitKind::Permission)
    } else if signals.question {
        Activity::Waiting(WaitKind::Question)
    } else if signals.working {
        Activity::Working
    } else {
        Activity::Idle
    }
}

pub(super) fn detail(locale: LocaleContext, activity: Activity) -> String {
    let key = match activity {
        Activity::Waiting(WaitKind::Permission) => "tui.iterm_status_permission",
        Activity::Waiting(WaitKind::Trust) => "tui.iterm_status_trust",
        Activity::Waiting(WaitKind::Question) => "tui.iterm_status_question",
        Activity::Idle | Activity::Working => return String::new(),
    };
    sanitize(locale.text(key))
}

pub(super) fn host(term_program: &str, iterm_session: bool, tmux: bool, term: &str) -> Host {
    Host {
        iterm: term_program == "iTerm.app" || iterm_session,
        multiplexed: tmux || term.starts_with("screen") || term.starts_with("tmux"),
    }
}

pub(super) fn sanitize(text: &str) -> String {
    let mut out = String::new();
    let mut count = 0;
    for ch in text.chars() {
        if count == DETAIL_CHARS {
            break;
        }
        if ch.is_control() {
            if count > 0 && !out.ends_with(' ') {
                out.push(' ');
                count += 1;
            }
            continue;
        }
        out.push(if ch == ';' { ',' } else { ch });
        count += 1;
    }
    while out.ends_with(' ') {
        out.pop();
    }
    out
}

/// 相同状态不重复写终端。返回 true 表示这次应当发送。
pub(super) fn replace_when_changed(
    previous: &mut Option<(Activity, String)>,
    activity: Activity,
    detail: &str,
) -> bool {
    if previous
        .as_ref()
        .is_some_and(|(prior, text)| *prior == activity && text == detail)
    {
        return false;
    }
    *previous = Some((activity, detail.to_owned()));
    true
}

pub(super) fn report(activity: Activity, detail: &str, host: Host) -> Vec<u8> {
    let detail = sanitize(detail);
    let mut out = Vec::new();
    if iterm_tab(host) {
        out.extend(osc("21337", &iterm_body(activity, &detail)));
    }
    out.extend(osc("7501", &program_body(activity, &detail)));
    out
}

pub(super) fn clear_report(host: Host) -> Vec<u8> {
    let mut out = Vec::new();
    if iterm_tab(host) {
        out.extend(osc("21337", "status=;indicator=;status-color=;detail="));
    }
    out.extend(osc("7501", "state=clear"));
    out
}

/// 终端标签：`旋转字符 阶段 - 会话名`。空闲时只留会话名。
pub(super) fn compose_tab_title(
    spinner: Option<&str>,
    activity: Option<&str>,
    name: &str,
) -> String {
    let mut prefix = String::new();
    for part in [spinner, activity] {
        let Some(part) = part.map(str::trim).filter(|part| !part.is_empty()) else {
            continue;
        };
        if !prefix.is_empty() {
            prefix.push(' ');
        }
        prefix.push_str(part);
    }
    let name = name.trim();
    if prefix.is_empty() && name.is_empty() {
        return "CLAT".to_owned();
    }
    if prefix.is_empty() || name.is_empty() {
        return if name.is_empty() {
            prefix
        } else {
            name.to_owned()
        };
    }
    format!("{prefix} - {name}")
}

pub(super) fn sanitize_title(text: &str) -> String {
    let mut out = String::new();
    let mut count = 0;
    for ch in text.chars() {
        if count == TITLE_CHARS {
            break;
        }
        if ch.is_control() {
            if count > 0 && !out.ends_with(' ') {
                out.push(' ');
                count += 1;
            }
            continue;
        }
        out.push(ch);
        count += 1;
    }
    while out.ends_with(' ') {
        out.pop();
    }
    out
}

/// 图标名变化才重发。返回 true 表示这次应当发送。
pub(super) fn replace_title(previous: &mut Option<String>, title: &str) -> bool {
    if previous.as_deref() == Some(title) {
        return false;
    }
    *previous = Some(title.to_owned());
    true
}

/// `OSC 0` 同时设置图标名和窗口标题。iTerm2 用图标名作为会话名，
/// 也就是标签主标题。
pub(super) fn title_report(title: &str) -> Vec<u8> {
    osc("0", title)
}

pub(super) fn publish(activity: Activity, detail: &str, title: &str) {
    if !std::io::stdout().is_terminal() {
        return;
    }
    let detail = sanitize(detail);
    let title = sanitize_title(title);
    let mut bytes = Vec::new();
    LAST.with(|last| {
        let mut last = last.borrow_mut();
        if replace_when_changed(&mut last.activity, activity, &detail) {
            bytes.extend(report(activity, &detail, host_from_env()));
        }
        if replace_title(&mut last.title, &title) {
            bytes.extend(title_report(&title));
        }
    });
    if !bytes.is_empty() {
        write_stdout(&bytes);
    }
}

pub(super) fn clear() {
    LAST.with(|last| *last.borrow_mut() = Reported::empty());
    if std::io::stdout().is_terminal() {
        let mut bytes = clear_report(host_from_env());
        bytes.extend(title_report(""));
        write_stdout(&bytes);
    }
}

impl super::App {
    pub(super) fn tab_title(&self) -> String {
        let activity = self.tab_activity_label();
        compose_tab_title(
            activity.map(|_| super::status::spinner_frame(self.animation_tick())),
            activity,
            &self.tab_session_name(),
        )
    }

    fn tab_session_name(&self) -> String {
        self.session_title
            .as_deref()
            .map(str::trim)
            .filter(|title| !title.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| {
                self.project
                    .root()
                    .file_name()
                    .and_then(|name| name.to_str())
                    .filter(|name| !name.is_empty())
                    .unwrap_or("CLAT")
                    .to_owned()
            })
    }

    fn tab_activity_label(&self) -> Option<&'static str> {
        if self.cancel_requested && (self.phases.phase.is_some() || self.compact_handle.is_some()) {
            return Some(self.locale.text("tui.cancelling"));
        }
        if let Some(phase) = self.phases.phase {
            return Some(self.locale.text(phase.tab_key()));
        }
        self.compact_handle
            .is_some()
            .then(|| self.locale.text("tui.compacting_progress"))
    }
}

fn iterm_tab(host: Host) -> bool {
    host.iterm && !host.multiplexed
}

fn iterm_body(activity: Activity, detail: &str) -> String {
    let (status, indicator, color) = match activity {
        Activity::Working => ("working", "#ff9500", "#ff9500"),
        Activity::Waiting(_) => ("waiting", "#5f87ff", "#5f87ff"),
        Activity::Idle => ("idle", "#00d75f", "#888888"),
    };
    format!("status={status};indicator={indicator};status-color={color};detail={detail}")
}

fn program_body(activity: Activity, detail: &str) -> String {
    let mut parts = vec![state_key(activity), "app=clat".to_owned()];
    if let Activity::Waiting(kind) = activity {
        parts.insert(1, kind_key(kind));
    }
    if !detail.is_empty() {
        let msg = base64::engine::general_purpose::STANDARD.encode(detail.as_bytes());
        parts.push(format!("msg={msg}"));
    }
    parts.join(":")
}

fn state_key(activity: Activity) -> String {
    let state = match activity {
        Activity::Idle => "idle",
        Activity::Working => "working",
        Activity::Waiting(_) => "blocked",
    };
    format!("state={state}")
}

fn kind_key(kind: WaitKind) -> String {
    let kind = match kind {
        WaitKind::Question => "question",
        WaitKind::Permission | WaitKind::Trust => "permission",
    };
    format!("kind={kind}")
}

fn osc(code: &str, body: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(code.len() + body.len() + 4);
    out.extend_from_slice(b"\x1b]");
    out.extend_from_slice(code.as_bytes());
    out.push(b';');
    out.extend_from_slice(body.as_bytes());
    out.extend_from_slice(b"\x1b\\");
    out
}

fn host_from_env() -> Host {
    host(
        &std::env::var("TERM_PROGRAM").unwrap_or_default(),
        std::env::var_os("ITERM_SESSION_ID").is_some(),
        std::env::var_os("TMUX").is_some(),
        &std::env::var("TERM").unwrap_or_default(),
    )
}

fn write_stdout(bytes: &[u8]) {
    let mut out = std::io::stdout();
    let _ = out.write_all(bytes);
    let _ = out.flush();
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::Engine;

    fn signals(trust: bool, permission: bool, question: bool, working: bool) -> Signals {
        Signals {
            trust,
            permission,
            question,
            working,
        }
    }

    fn text(bytes: &[u8]) -> String {
        String::from_utf8(bytes.to_vec()).expect("status report is ASCII")
    }

    #[test]
    fn waiting_outranks_a_running_turn_and_trust_outranks_permission() {
        assert_eq!(
            activity(signals(true, true, true, true)),
            Activity::Waiting(WaitKind::Trust)
        );
        assert_eq!(
            activity(signals(false, true, true, true)),
            Activity::Waiting(WaitKind::Permission)
        );
        assert_eq!(
            activity(signals(false, false, true, true)),
            Activity::Waiting(WaitKind::Question)
        );
        assert_eq!(
            activity(signals(false, false, false, true)),
            Activity::Working
        );
        assert_eq!(
            activity(signals(false, false, false, false)),
            Activity::Idle
        );
    }

    #[test]
    fn iterm_tab_status_uses_stable_english_keywords() {
        let host = Host {
            iterm: true,
            multiplexed: false,
        };
        let waiting = text(&report(
            Activity::Waiting(WaitKind::Permission),
            "Waiting for permission",
            host,
        ));
        assert!(waiting.contains("\u{1b}]21337;status=waiting;indicator=#5f87ff;status-color=#5f87ff;detail=Waiting for permission\u{1b}\\"));
        assert!(waiting.contains("state=blocked:kind=permission:app=clat:msg="));
        let working = text(&report(Activity::Working, "", host));
        assert!(working.contains("status=working;indicator=#ff9500;status-color=#ff9500;detail="));
        assert!(working.contains("state=working:app=clat"));
        assert!(!working.contains("msg="));
        let idle = text(&report(Activity::Idle, "", host));
        assert!(
            idle.contains("status=idle;indicator=#00d75f;status-color=#888888;detail=\u{1b}\\")
        );
        assert!(idle.contains("state=idle:app=clat\u{1b}\\"));
        let cleared = text(&clear_report(host));
        assert!(cleared.contains("\u{1b}]21337;status=;indicator=;status-color=;detail=\u{1b}\\"));
        assert!(cleared.contains("\u{1b}]7501;state=clear\u{1b}\\"));
    }

    #[test]
    fn question_and_trust_keep_their_blocked_kind() {
        let host = Host {
            iterm: false,
            multiplexed: false,
        };
        let question = text(&report(
            Activity::Waiting(WaitKind::Question),
            "answer",
            host,
        ));
        assert!(question.contains("state=blocked:kind=question:app=clat:msg="));
        assert!(!question.contains("21337"));
        let trust = text(&report(Activity::Waiting(WaitKind::Trust), "trust", host));
        assert!(trust.contains("kind=permission"));
        let message = question
            .split("msg=")
            .nth(1)
            .and_then(|value| value.split('\u{1b}').next())
            .expect("message");
        let decoded = base64::engine::general_purpose::STANDARD
            .decode(message)
            .expect("base64");
        assert_eq!(decoded, b"answer");
    }

    #[test]
    fn multiplexer_keeps_program_status_and_drops_the_iterm_private_sequence() {
        let inside = host("iTerm.app", true, true, "tmux-256color");
        assert!(inside.iterm && inside.multiplexed);
        let report = text(&report(Activity::Working, "", inside));
        assert!(report.contains("\u{1b}]7501;state=working:app=clat\u{1b}\\"));
        assert!(!report.contains("21337"));
        assert!(!text(&clear_report(inside)).contains("21337"));
        assert_eq!(
            host("Apple_Terminal", false, false, "xterm-256color"),
            Host {
                iterm: false,
                multiplexed: false,
            }
        );
        assert!(host("", true, false, "xterm-256color").iterm);
        assert!(host("iTerm.app", false, false, "screen").multiplexed);
    }

    #[test]
    fn detail_cannot_break_the_osc_payload() {
        let dirty = sanitize("Allow; edit\nnow\u{1b}]21337;status=idle");
        assert_eq!(dirty, "Allow, edit now ]21337,status=idle");
        let report = text(&report(
            Activity::Waiting(WaitKind::Permission),
            &dirty,
            Host {
                iterm: true,
                multiplexed: false,
            },
        ));
        let iterm = report
            .split("\u{1b}]21337;")
            .nth(1)
            .and_then(|body| body.split("\u{1b}\\").next())
            .expect("iterm body");
        assert!(iterm.starts_with("status=waiting;"));
        assert_eq!(
            iterm.matches(';').count(),
            3,
            "status, indicator, status-color and detail stay four fields"
        );
    }

    #[test]
    fn working_title_leads_with_the_spinner_and_phase() {
        let title = compose_tab_title(Some("⠋"), Some("Thinking…"), "始终允许专用地址段");
        assert_eq!(title, "⠋ Thinking… - 始终允许专用地址段");
        assert_eq!(compose_tab_title(None, None, "clat"), "clat");
        assert_eq!(compose_tab_title(Some(" "), Some(""), "clat"), "clat");
        assert_eq!(compose_tab_title(Some("⠋"), None, "clat"), "⠋ - clat");
        let report = text(&title_report(&title));
        assert!(report.starts_with("\u{1b}]0;⠋ Thinking… - 始终允许专用地址段"));
        assert!(report.ends_with("\u{1b}\\"));
        assert_eq!(report.matches('\u{1b}').count(), 2);
    }

    #[test]
    fn spinner_frame_changes_resend_the_title() {
        let mut previous = None;
        let first = compose_tab_title(Some("⠋"), Some("Thinking…"), "clat");
        let next = compose_tab_title(Some("⠙"), Some("Thinking…"), "clat");
        assert!(replace_title(&mut previous, &first));
        assert!(!replace_title(&mut previous, &first));
        assert!(replace_title(&mut previous, &next));
    }

    #[test]
    fn session_title_becomes_the_terminal_icon_name() {
        let title = sanitize_title("始终允许专用地址段\nnext\u{1b}]0;cargo");
        assert_eq!(title, "始终允许专用地址段 next ]0;cargo");
        let report = text(&title_report(&title));
        assert!(report.starts_with("\u{1b}]0;始终允许专用地址段"));
        assert!(report.ends_with("\u{1b}\\"));
        assert_eq!(report.matches('\u{1b}').count(), 2);
        assert!(!report.contains("21337"));
    }

    #[test]
    fn title_changes_are_independent_of_status() {
        let mut title = None;
        assert!(replace_title(&mut title, "clat"));
        assert!(!replace_title(&mut title, "clat"));
        assert!(replace_title(&mut title, "始终允许专用地址段"));
    }

    #[test]
    fn unchanged_status_is_not_resent() {
        let mut previous = None;
        assert!(replace_when_changed(&mut previous, Activity::Working, ""));
        assert!(!replace_when_changed(&mut previous, Activity::Working, ""));
        assert!(replace_when_changed(
            &mut previous,
            Activity::Waiting(WaitKind::Question),
            "Waiting for an answer"
        ));
        assert!(!replace_when_changed(
            &mut previous,
            Activity::Waiting(WaitKind::Question),
            "Waiting for an answer"
        ));
    }
}
