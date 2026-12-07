use super::*;
use crate::dsh::{jobs as api, mux::JobStream};

mod panel;

pub(super) struct Panel {
    session: String,
    stream: JobStream,
    jobs: Vec<api::Job>,
    selected: usize,
    phase: Phase,
    output: Option<Observation>,
    confirm: Option<String>,
    kill_pending: bool,
    notice: Option<&'static str>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    Loading,
    Ready,
    Failed,
    Unavailable,
}

struct Observation {
    job: api::Job,
    stream: JobStream,
    output: api::Output,
    phase: Phase,
    from_bottom: usize,
    max_offset: std::cell::Cell<usize>,
    settled: bool,
}

impl Panel {
    fn new(session: String, stream: JobStream) -> Self {
        Self {
            session,
            stream,
            jobs: Vec::new(),
            selected: 0,
            phase: Phase::Loading,
            output: None,
            confirm: None,
            kill_pending: false,
            notice: None,
        }
    }

    fn roster(&mut self, frame: api::Frame) {
        match frame {
            api::Frame::Item(api::Item::Rows { jobs }) => {
                let selected = self.jobs.get(self.selected).map(|row| &row.id);
                self.selected = jobs
                    .iter()
                    .position(|row| Some(&row.id) == selected)
                    .unwrap_or_else(|| self.selected.min(jobs.len().saturating_sub(1)));
                self.jobs = jobs;
                self.phase = Phase::Ready;
                if self.confirm.as_ref().is_some_and(|id| !self.can_stop(id)) {
                    self.confirm = None;
                    self.notice = Some("tui.dsh_job_not_running");
                }
            }
            api::Frame::Unavailable => self.phase = Phase::Unavailable,
            api::Frame::Ended if self.phase == Phase::Unavailable => {}
            _ => self.phase = Phase::Failed,
        }
    }

    fn can_stop(&self, id: &str) -> bool {
        self.phase == Phase::Ready
            && self
                .jobs
                .iter()
                .any(|row| row.id == id && row.status == api::Status::Running)
    }

    fn scroll(&mut self, delta: isize) {
        if let Some(observation) = &mut self.output {
            observation.from_bottom = observation
                .from_bottom
                .saturating_add_signed(-delta)
                .min(observation.max_offset.get());
        } else {
            self.selected = self
                .selected
                .saturating_add_signed(delta)
                .min(self.jobs.len().saturating_sub(1));
        }
    }

    fn open_output(&mut self, mux: &crate::dsh::mux::MuxController) {
        let Some(job) = self
            .jobs
            .get(self.selected)
            .filter(|_| self.phase == Phase::Ready)
        else {
            return;
        };
        if let Some(stream) = mux.open_job(api::Stream::Output {
            owner: job.owner.as_deref(),
            job: &job.id,
        }) {
            self.output = Some(Observation {
                job: job.clone(),
                stream,
                output: api::Output::default(),
                phase: Phase::Loading,
                from_bottom: 0,
                max_offset: std::cell::Cell::new(0),
                settled: false,
            });
        } else {
            self.notice = Some("tui.dsh_job_stream_failed");
        }
    }
}

impl Observation {
    fn frame(&mut self, frame: api::Frame) {
        match frame {
            api::Frame::Item(api::Item::Opened { job, from })
                if self.phase == Phase::Loading && self.job.id == job.id =>
            {
                self.job = job;
                self.output.anchor(from);
                self.phase = Phase::Ready;
            }
            api::Frame::Item(api::Item::Output {
                chunks,
                next,
                lossy,
            }) if self.phase == Phase::Ready && !self.settled => {
                if !self.output.update(chunks, next, lossy) {
                    self.phase = Phase::Failed;
                }
            }
            api::Frame::Item(api::Item::Status { job })
                if self.phase == Phase::Ready && self.job.id == job.id =>
            {
                self.job = job;
                self.settled = true;
            }
            api::Frame::Unavailable => self.phase = Phase::Unavailable,
            api::Frame::Ended if self.settled || self.phase == Phase::Unavailable => {}
            _ => self.phase = Phase::Failed,
        }
    }
}

impl App {
    pub(in crate::tui) fn open_dsh_jobs(&mut self) {
        let Some(dsh) = self.dsh.as_mut().filter(|dsh| dsh.connected) else {
            self.flash_message(UiMessage::new("tui.dsh_connecting"));
            return;
        };
        let Some(session) = dsh.current_session().map(str::to_owned) else {
            self.flash_message(UiMessage::new("tui.dsh_no_session"));
            return;
        };
        let Some(stream) = dsh
            .mux
            .as_ref()
            .and_then(|mux| mux.open_job(api::Stream::Rows { session: &session }))
        else {
            self.flash_message(UiMessage::new("tui.dsh_job_stream_failed"));
            return;
        };
        dsh.jobs = Some(Panel::new(session, stream));
    }

    pub(in crate::tui) fn dsh_jobs_open(&self) -> bool {
        self.dsh.as_ref().is_some_and(|dsh| dsh.jobs.is_some())
    }

    pub(super) fn dsh_job_frame(&mut self, stream: &str, frame: api::Frame) {
        let Some(panel) = self
            .dsh
            .as_mut()
            .filter(|dsh| dsh.connected)
            .and_then(|dsh| dsh.jobs.as_mut())
        else {
            return;
        };
        if stream == panel.stream.id {
            panel.roster(frame);
        } else if let Some(output) = &mut panel.output
            && stream == output.stream.id
        {
            output.frame(frame);
        }
    }

    pub(super) fn dsh_job_killed(
        &mut self,
        generation: u64,
        session: &str,
        roster: &str,
        result: Result<api::KillOutcome, crate::dsh::client::DshApiError>,
    ) {
        let Some(panel) = self
            .dsh
            .as_mut()
            .filter(|dsh| {
                dsh.connected
                    && dsh.generation == generation
                    && dsh.current_session() == Some(session)
            })
            .and_then(|dsh| dsh.jobs.as_mut())
            .filter(|panel| panel.stream.id == roster && panel.kill_pending)
        else {
            return;
        };
        panel.kill_pending = false;
        panel.notice = Some(match result {
            Ok(api::KillOutcome::Requested) => "tui.dsh_job_stop_requested",
            Ok(api::KillOutcome::AlreadyFinished) => "tui.dsh_job_not_running",
            Err(_) => "tui.dsh_job_stop_unknown",
        });
    }

    pub(in crate::tui) fn dsh_jobs_key(&mut self, key: KeyEvent) -> bool {
        let Some(dsh) = &mut self.dsh else {
            return false;
        };
        let Some(panel) = &mut dsh.jobs else {
            return false;
        };
        if key.code == KeyCode::Esc {
            if panel.confirm.take().is_none() && panel.output.take().is_none() {
                dsh.jobs = None;
            }
            return true;
        }
        if !dsh.connected
            || key
                .modifiers
                .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
        {
            return true;
        }
        if let Some(job) = panel.confirm.as_ref() {
            if key.code == KeyCode::Enter && panel.can_stop(job) && !panel.kill_pending {
                let job = panel.confirm.take().unwrap();
                dsh.request_job_stop(job);
            }
            return true;
        }
        match key.code {
            KeyCode::Up => panel.scroll(-1),
            KeyCode::Down => panel.scroll(1),
            KeyCode::PageUp => panel.scroll(-10),
            KeyCode::PageDown => panel.scroll(10),
            KeyCode::Enter if panel.output.is_none() => {
                if let Some(mux) = &dsh.mux {
                    panel.open_output(mux);
                }
            }
            KeyCode::Char('s' | 'S') if !panel.kill_pending => {
                let target = panel
                    .output
                    .as_ref()
                    .map(|o| &o.job)
                    .or_else(|| panel.jobs.get(panel.selected));
                panel.confirm = target
                    .filter(|job| panel.can_stop(&job.id))
                    .map(|job| job.id.clone());
            }
            _ => {}
        }
        true
    }
}

impl DshState {
    fn request_job_stop(&mut self, job: String) {
        let Some(panel) = &mut self.jobs else { return };
        let session = panel.session.clone();
        let roster = panel.stream.id.clone();
        let generation = self.generation;
        let client = self.client.clone();
        let events = self.events.clone();
        panel.kill_pending = true;
        panel.notice = None;
        std::thread::spawn(move || {
            let result = api::kill(&client, &session, &job);
            let _ = events.send(DshEvent::Reply(TaskReply::JobKilled {
                generation,
                session,
                roster,
                result,
            }));
        });
    }
}
