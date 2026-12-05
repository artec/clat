use super::*;

const MAX_SETTLED_ROWS: usize = 128;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SubagentRunStatus {
    Running,
    Completed,
    Cancelled,
    Failed,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct SubagentRunItemDto {
    pub session_id: String,
    pub parent_session_id: String,
    pub role: SubagentRole,
    pub task_preview: String,
    pub status: SubagentRunStatus,
    pub started_at_ms: u64,
    pub elapsed_ms: Option<u64>,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub summary: Option<String>,
    pub error: Option<String>,
    pub depth: u8,
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct SubagentListDto {
    pub enabled: bool,
    pub items: Vec<SubagentRunItemDto>,
}

pub(super) struct Worker {
    pub(super) cancel: CancelToken,
    item: SubagentRunItemDto,
    started: Instant,
    accepting_cancel: bool,
}

pub(super) struct WorkerGuard {
    service: Arc<SubagentService>,
    id: String,
}

impl Inner {
    pub(super) fn enabled(&self, parent: Option<&SessionId>) -> bool {
        !self.closing
            && match parent {
                Some(id) => !self.disabled_sessions.contains(id),
                None => !self.pending_disabled,
            }
    }
}

impl SubagentService {
    pub(crate) fn snapshot(&self, parent: Option<&SessionId>) -> SubagentListDto {
        let Ok(inner) = self.inner.lock() else {
            return SubagentListDto::default();
        };
        let owns = |item: &SubagentRunItemDto| {
            parent.is_some_and(|id| id.as_str() == item.parent_session_id)
        };
        let mut items: Vec<_> = inner
            .settled
            .iter()
            .filter(|item| owns(item))
            .cloned()
            .collect();
        items.extend(
            inner
                .workers
                .iter()
                .filter(|worker| owns(&worker.item))
                .map(|worker| {
                    let mut item = worker.item.clone();
                    item.elapsed_ms = Some(elapsed_ms(worker.started));
                    item
                }),
        );
        items.sort_by(|a, b| {
            (a.started_at_ms, &a.session_id).cmp(&(b.started_at_ms, &b.session_id))
        });
        SubagentListDto {
            enabled: inner.enabled(parent),
            items,
        }
    }

    pub(crate) fn cancel_worker(&self, parent: &SessionId, child: &str) -> Result<bool, String> {
        let inner = self.inner.lock().map_err(|_| "subagent lock poisoned")?;
        let Some(worker) = inner.workers.iter().find(|worker| {
            worker.accepting_cancel
                && worker.item.parent_session_id == parent.as_str()
                && worker.item.session_id == child
                && !worker.cancel.is_cancelled()
        }) else {
            return Ok(false);
        };
        worker.cancel.cancel();
        Ok(true)
    }

    pub(super) fn register_worker(
        self: &Arc<Self>,
        parent: &SessionId,
        id: &str,
        task: &SubagentTask,
        cancel: CancelToken,
    ) -> Result<WorkerGuard, String> {
        let mut inner = self.inner.lock().map_err(|_| "subagent lock poisoned")?;
        if inner.closing {
            cancel.cancel();
            return Err("subagent service is closing".into());
        }
        inner.workers.push(Worker {
            cancel,
            started: Instant::now(),
            accepting_cancel: true,
            item: SubagentRunItemDto {
                session_id: id.to_owned(),
                parent_session_id: parent.as_str().to_owned(),
                role: task.role,
                task_preview: task.task.clone(),
                status: SubagentRunStatus::Running,
                started_at_ms: jiff::Timestamp::now().as_millisecond().max(0) as u64,
                elapsed_ms: None,
                input_tokens: 0,
                output_tokens: 0,
                summary: None,
                error: None,
                depth: 1,
            },
        });
        Ok(WorkerGuard {
            service: Arc::clone(self),
            id: id.to_owned(),
        })
    }
}

impl WorkerGuard {
    pub(super) fn usage(&self, usage: &Usage) {
        self.with_worker(|worker| {
            worker.item.input_tokens = usage.input_tokens;
            worker.item.output_tokens = usage.output_tokens;
        });
    }

    pub(super) fn preview(&self, text: &str) {
        self.with_worker(|worker| worker.item.summary = Some(text.to_owned()));
    }

    pub(super) fn begin_settlement(&self) -> bool {
        self.with_worker(|worker| {
            worker.accepting_cancel = false;
            worker.cancel.is_cancelled()
        })
        .unwrap_or(false)
    }

    pub(super) fn finish(&self, result: &SubagentResult, persistence_error: Option<&str>) {
        self.with_worker(|worker| {
            let item = &mut worker.item;
            item.elapsed_ms = Some(result.elapsed_ms);
            item.input_tokens = result.usage.input_tokens;
            item.output_tokens = result.usage.output_tokens;
            item.status = match (persistence_error, result.stop_reason.as_str()) {
                (None, "completed") => {
                    item.summary = Some(result.output.clone());
                    SubagentRunStatus::Completed
                }
                (None, "aborted") => SubagentRunStatus::Cancelled,
                (error, _) => {
                    item.error = Some(error.unwrap_or(&result.output).to_owned());
                    SubagentRunStatus::Failed
                }
            };
        });
    }

    fn with_worker<T>(&self, operation: impl FnOnce(&mut Worker) -> T) -> Option<T> {
        let mut inner = self.service.inner.lock().ok()?;
        inner
            .workers
            .iter_mut()
            .find(|worker| worker.item.session_id == self.id)
            .map(operation)
    }
}

impl Drop for WorkerGuard {
    fn drop(&mut self) {
        if let Ok(mut inner) = self.service.inner.lock()
            && let Some(index) = inner
                .workers
                .iter()
                .position(|worker| worker.item.session_id == self.id)
        {
            let mut worker = inner.workers.swap_remove(index);
            if worker.item.status == SubagentRunStatus::Running {
                worker.item.status = SubagentRunStatus::Failed;
                worker.item.elapsed_ms = Some(elapsed_ms(worker.started));
            }
            if inner.settled.len() == MAX_SETTLED_ROWS {
                inner.settled.pop_front();
            }
            inner.settled.push_back(worker.item);
            self.service.settled.notify_all();
        }
    }
}

fn elapsed_ms(started: Instant) -> u64 {
    u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX)
}
