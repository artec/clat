//! Keep capture alive only while this Desktop page is receiving frames and the
//! local Host still reports an authorized Computer Use target.
use super::{PreviewRequest, window_stream};
use clat_core::client_ports::host::{ComputerUsePreview, HostClient};
use serde_json::{Value, json};
use std::{
    collections::VecDeque,
    sync::{Arc, Mutex, atomic::AtomicU64},
    thread,
    time::{Duration, Instant},
};

const CHECK_INTERVAL: Duration = Duration::from_millis(170);
const IDLE_CHECK_INTERVAL: Duration = Duration::from_millis(300);
const VIEWER_TIMEOUT: Duration = Duration::from_millis(750);
static SEQUENCE: AtomicU64 = AtomicU64::new(1);
static WORKER: Mutex<Option<Worker>> = Mutex::new(None);
static DISMISSED: Mutex<VecDeque<String>> = Mutex::new(VecDeque::new());

struct Worker {
    viewer: String,
    host: String,
    project: String,
    session: String,
    shared: Arc<Mutex<State>>,
    thread: thread::Thread,
}

struct State {
    last_read: Option<Instant>,
    current_run: Option<String>,
    frame: Option<Published>,
}

struct Published {
    frames: Arc<window_stream::Frames>,
    until: Instant,
}

impl State {
    fn connected(&self) -> bool {
        self.last_read
            .is_some_and(|read| read.elapsed() < VIEWER_TIMEOUT)
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        let mut state = self.shared.lock().expect("preview viewer");
        state.last_read = None;
        state.frame = None;
        self.thread.unpark();
    }
}

pub(super) fn request(host: HostClient, request: PreviewRequest) -> Value {
    match request {
        PreviewRequest::Status => json!({"status": window_stream::access(false)}),
        PreviewRequest::RequestAccess => json!({"status": window_stream::access(true)}),
        PreviewRequest::Stop { viewer, dismiss } => {
            let mut worker = WORKER.lock().expect("preview worker");
            if worker
                .as_ref()
                .is_some_and(|worker| worker.viewer == viewer)
                && let Some(current) = worker.take()
            {
                let run = current
                    .shared
                    .lock()
                    .expect("preview viewer")
                    .current_run
                    .clone();
                if dismiss && let Some(run) = run {
                    dismiss_run(run);
                }
            }
            Value::Null
        }
        PreviewRequest::Frame {
            viewer,
            project,
            session,
            previous,
        } => read_frame(host, viewer, project, session, previous),
    }
}

fn read_frame(
    host: HostClient,
    viewer: String,
    project: String,
    session: String,
    previous: Option<u64>,
) -> Value {
    let mut worker = WORKER.lock().expect("preview worker");
    if worker.as_ref().is_none_or(|current| {
        current.viewer != viewer
            || current.host != host.instance_id()
            || current.project != project
            || current.session != session
            || !current.shared.lock().expect("preview viewer").connected()
    }) {
        *worker = None;
        if window_stream::access(false) != "granted" {
            return Value::Null;
        }
        *worker = Worker::spawn(host, viewer, project, session);
    }
    let Some(worker) = worker.as_ref() else {
        return Value::Null;
    };
    let mut state = worker.shared.lock().expect("preview viewer");
    state.last_read = Some(Instant::now());
    let Some(current) = state.frame.as_ref() else {
        return Value::Null;
    };
    let valid_ms = current
        .until
        .saturating_duration_since(Instant::now())
        .as_millis() as u64;
    if valid_ms == 0 {
        return Value::Null;
    }
    let Some((serial, jpeg)) = current.frames.read(previous) else {
        return Value::Null;
    };
    json!({"serial": serial, "jpeg": jpeg, "validMs": valid_ms})
}

fn dismiss_run(run: String) {
    let mut dismissed = DISMISSED.lock().expect("dismissed previews");
    if !dismissed.contains(&run) {
        if dismissed.len() == 32 {
            dismissed.pop_front();
        }
        dismissed.push_back(run);
    }
}

impl Worker {
    fn spawn(host: HostClient, viewer: String, project: String, session: String) -> Option<Self> {
        let shared = Arc::new(Mutex::new(State {
            last_read: Some(Instant::now()),
            current_run: None,
            frame: None,
        }));
        let channel = shared.clone();
        let instance = host.instance_id().to_owned();
        let (target_project, target_session) = (project.clone(), session.clone());
        let worker = thread::Builder::new()
            .name("clat-window-preview".into())
            .spawn(move || follow(host, &target_project, &target_session, &channel))
            .ok()?;
        Some(Self {
            viewer,
            host: instance,
            project,
            session,
            shared,
            thread: worker.thread().clone(),
        })
    }
}

fn authorized(
    host: &HostClient,
    project: &str,
    session: &str,
) -> Option<(ComputerUsePreview, String, Instant)> {
    let checked_at = Instant::now();
    let target = host.computer_use_preview(project, session).ok().flatten()?;
    let run = format!("{}/{}", host.instance_id(), target.run_id);
    if DISMISSED.lock().expect("dismissed previews").contains(&run) {
        return None;
    }
    let lifetime = Duration::from_millis(target.recent_ms.unwrap_or(500).min(500));
    let until = checked_at + lifetime;
    (until > Instant::now()).then_some((target, run, until))
}

struct Capture {
    run: String,
    process: String,
    pid: i32,
    stream: window_stream::WindowStream,
}

fn follow(host: HostClient, project: &str, session: &str, shared: &Mutex<State>) {
    let mut capture = None;
    while shared.lock().expect("preview viewer").connected() {
        let until = objc2::rc::autoreleasepool(|_| {
            refresh_capture(&host, project, session, shared, &mut capture)
        });
        let delay = until
            .map(|deadline| {
                deadline
                    .saturating_duration_since(Instant::now())
                    .min(CHECK_INTERVAL)
            })
            .unwrap_or(IDLE_CHECK_INTERVAL);
        thread::park_timeout(delay);
    }
    let mut state = shared.lock().expect("preview viewer");
    state.frame = None;
    state.last_read = None;
}

fn refresh_capture(
    host: &HostClient,
    project: &str,
    session: &str,
    shared: &Mutex<State>,
    capture: &mut Option<Capture>,
) -> Option<Instant> {
    let target = (window_stream::access(false) == "granted")
        .then(|| authorized(host, project, session))
        .flatten();
    let Some((target, run, until)) = target else {
        *capture = None;
        shared.lock().expect("preview viewer").frame = None;
        return None;
    };
    let same = |current: &Capture| {
        current.pid == target.pid
            && current.process == target.process_identity
            && current.run == run
    };
    if capture
        .as_ref()
        .is_none_or(|current| !same(current) || current.stream.frames.stopped())
    {
        *capture = None;
        shared.lock().expect("preview viewer").frame = None;
        let window = window_stream::find_window(target.pid)?;
        let (fresh, fresh_run, _) = authorized(host, project, session)?;
        if fresh.pid != target.pid
            || fresh.process_identity != target.process_identity
            || fresh_run != run
            || !shared.lock().expect("preview viewer").connected()
        {
            return None;
        }
        let stopped_run = run.clone();
        let stream = window_stream::WindowStream::start(&window, &SEQUENCE, move || {
            dismiss_run(stopped_run.clone())
        })?;
        *capture = Some(Capture {
            pid: target.pid,
            process: target.process_identity,
            run,
            stream,
        });
        return Some(Instant::now());
    }
    let current = capture.as_ref()?;
    let mut state = shared.lock().expect("preview viewer");
    if state.connected() {
        state.current_run = Some(run);
        state.frame = Some(Published {
            frames: current.stream.frames.clone(),
            until,
        });
    }
    Some(until)
}
