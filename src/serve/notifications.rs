//! A host-wide SSE projection avoids pinning every mounted project with a live
//! per-project connection. Reclamation and the existing writer lease stay intact.
use super::state::ServeShared;
use crate::host_client::{HostNotification, NotificationCompletion, NotificationOutcome};
use std::collections::BTreeMap;
use std::io::{self, Write};
use std::net::TcpStream;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, mpsc};

struct Subscriber {
    sessions: bool,
    tx: mpsc::SyncSender<HostNotification>,
}

#[derive(Default)]
pub(super) struct Notifications {
    next: AtomicU64,
    subscribers: Mutex<BTreeMap<u64, Subscriber>>,
}

impl Notifications {
    pub(super) fn has_subscribers(&self) -> bool {
        !self
            .subscribers
            .lock()
            .expect("notification subscribers")
            .is_empty()
    }

    pub(super) fn publish(&self, notification: HostNotification) {
        self.subscribers
            .lock()
            .expect("notification subscribers")
            .retain(|_, sub| {
                (!sub.sessions && notification.route_id.is_some())
                    || sub.tx.try_send(notification.clone()).is_ok()
            });
    }

    pub(super) fn subscribe(
        &self,
        sessions: bool,
    ) -> (
        u64,
        mpsc::Receiver<HostNotification>,
        mpsc::SyncSender<HostNotification>,
    ) {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = mpsc::sync_channel(256);
        let mut subscribers = self.subscribers.lock().expect("notification subscribers");
        if subscribers.len() < 16 {
            subscribers.insert(
                id,
                Subscriber {
                    sessions,
                    tx: tx.clone(),
                },
            );
        }
        (id, rx, tx)
    }
}

/// Subscribe before exposing a successful SSE response to the browser.
/// Otherwise a job can settle after the HTTP headers are visible but before
/// the receiver exists, losing the one event that clears its activity icon.
fn subscribed_stream(
    notifications: &Notifications,
    sessions: bool,
    write_head: impl FnOnce() -> io::Result<()>,
) -> io::Result<(
    u64,
    mpsc::Receiver<HostNotification>,
    mpsc::SyncSender<HostNotification>,
)> {
    let (id, queue, initial) = notifications.subscribe(sessions);
    if let Err(error) = write_head() {
        notifications
            .subscribers
            .lock()
            .expect("notification subscribers")
            .remove(&id);
        return Err(error);
    }
    Ok((id, queue, initial))
}

pub(super) fn handle(stream: &mut TcpStream, shared: &Arc<ServeShared>, sessions: bool) {
    let Some(host) = shared.host.lock().expect("host link").upgrade() else {
        return;
    };
    let Ok((id, queue, initial)) = subscribed_stream(&host.notifications, sessions, || {
        super::http::write_sse_head(stream)
    }) else {
        return;
    };
    let _ = stream.set_write_timeout(Some(std::time::Duration::from_secs(10)));
    for notice in host.pending_notifications() {
        if (sessions || notice.route_id.is_none()) && initial.try_send(notice).is_err() {
            break;
        }
    }
    drop(initial);
    while !host.is_stopping() {
        let result = match queue.recv_timeout(std::time::Duration::from_secs(1)) {
            Ok(notice) => serde_json::to_string(&notice)
                .map_err(std::io::Error::other)
                .and_then(|data| write!(stream, "event: notification\ndata: {data}\n\n")),
            Err(mpsc::RecvTimeoutError::Timeout) => stream.write_all(b": heartbeat\n\n"),
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        };
        if result.and_then(|_| stream.flush()).is_err() {
            break;
        }
    }
    host.notifications
        .subscribers
        .lock()
        .expect("notification subscribers")
        .remove(&id);
}

impl ServeShared {
    fn notification(&self, kind: &str, key: &str, session_id: Option<String>) -> HostNotification {
        let scope = self
            .notification_scope
            .lock()
            .expect("notification scope")
            .clone();
        HostNotification {
            id: format!("{scope}:{kind}:{key}"),
            kind: kind.into(),
            workspace_id: scope,
            project_root: self.notification_root.clone(),
            route_id: self.session_route.clone(),
            session_id,
            completion: None,
            sound_suppressed: false,
        }
    }

    pub(super) fn publish_job_notification(&self, job: &crate::background_jobs::JobView) {
        // The project directory is Host-wide; a job can belong to a different
        // project than the one whose stream the user is currently watching.
        // This silent invalidation is not a desktop completion notification.
        self.emit_notification(self.notification(
            "workspace.activity",
            &format!("job:{}:{}", job.id, job.state),
            Some(job.session.clone()),
        ));
        let Some(id) = job.notification_id.as_deref() else {
            return;
        };
        let mut notice = self.notification("job_finished", id, Some(job.session.clone()));
        // 无锁匹配附着会话的固定逻辑 ID，避免通知转发线程被无关子路由的 app 锁阻塞。
        notice.route_id = self.sessions.snapshot().into_iter().find_map(|child| {
            (child.bound_session_id.as_deref() == Some(job.session.as_str()))
                .then(|| child.session_route.clone())
                .flatten()
        });
        let outcome = match job.state.as_str() {
            "completed" => NotificationOutcome::Succeeded,
            "failed" => NotificationOutcome::Failed,
            "killed" => NotificationOutcome::Stopped,
            "interrupted" => NotificationOutcome::Interrupted,
            _ => NotificationOutcome::Unknown,
        };
        notice.completion = Some(NotificationCompletion {
            outcome,
            elapsed_ms: job
                .finished_at
                .and_then(|end| end.checked_sub(job.started_at))
                .and_then(|elapsed| elapsed.try_into().ok()),
        });
        self.emit_notification(notice);
    }

    pub(super) fn publish_run_completion(&self, event: &crate::RunEvent) {
        let outcome = match event {
            crate::RunEvent::RunCompleted { .. } => NotificationOutcome::Succeeded,
            crate::RunEvent::RunFailed { .. } => NotificationOutcome::Failed,
            _ => return,
        };
        self.publish_run_notification("completed", None, Some(outcome));
    }

    pub(super) fn publish_notification(&self, kind: &str, key: Option<&str>) {
        self.publish_run_notification(kind, key, None);
    }

    fn publish_run_notification(
        &self,
        kind: &str,
        key: Option<&str>,
        outcome: Option<NotificationOutcome>,
    ) {
        let notice = {
            let mut inner = self.inner.lock().expect("serve inner lock");
            let Some(run) = inner.active_run.as_mut() else {
                return;
            };
            let key = key.unwrap_or(&run.rpc_id);
            let mut notice = self.notification(kind, key, run.session_id.clone());
            notice.completion = outcome.map(|outcome| NotificationCompletion {
                outcome,
                elapsed_ms: run.started_at.elapsed().as_millis().try_into().ok(),
            });
            if notice.session_id.is_none() {
                run.notifications.push(notice);
                return;
            }
            notice
        };
        self.emit_notification(notice);
    }

    pub(super) fn emit_notification(&self, mut notice: HostNotification) {
        if let Some(host) = self.host.lock().expect("host link").upgrade() {
            if matches!(notice.kind.as_str(), "completed" | "job_finished") {
                notice.sound_suppressed = host.attention.any_foreground();
            }
            host.notifications.publish(notice);
        }
    }

    pub(super) fn completion_sound_suppressed(&self) -> bool {
        self.host
            .lock()
            .expect("host link")
            .upgrade()
            .is_some_and(|host| host.attention.any_foreground())
    }

    pub(super) fn pending_notifications(&self) -> Vec<HostNotification> {
        let approvals = self.pending.lock().expect("approvals");
        let questions = self.questions.0.lock().expect("questions");
        let session = self
            .inner
            .lock()
            .expect("serve inner lock")
            .active_run
            .as_ref()
            .and_then(|r| r.session_id.clone());
        if session.is_none() {
            return Vec::new();
        }
        approvals
            .keys()
            .map(|id| self.notification("approval", id, session.clone()))
            .chain(
                questions
                    .keys()
                    .map(|id| self.notification("question", id, session.clone())),
            )
            .collect()
    }
}

#[cfg(test)]
mod subscription_tests {
    use super::*;

    fn sample_notice() -> HostNotification {
        HostNotification {
            id: "default:workspace.activity:job:example:completed".into(),
            kind: "workspace.activity".into(),
            workspace_id: "default".into(),
            project_root: "/tmp/example".into(),
            route_id: None,
            session_id: Some("source-session".into()),
            completion: None,
            sound_suppressed: false,
        }
    }

    #[test]
    fn mc_audit_legacy_notifications_do_not_receive_scoped_events() {
        let notifications = Notifications::default();
        let (_, legacy, _) = notifications.subscribe(false);
        let (_, scoped, _) = notifications.subscribe(true);
        let mut notice = sample_notice();
        notice.route_id = Some("session-route".into());
        notifications.publish(notice);
        notifications.publish(sample_notice());
        assert!(legacy.try_recv().unwrap().route_id.is_none());
        assert!(legacy.try_recv().is_err());
        assert_eq!(
            scoped.try_recv().unwrap().route_id.as_deref(),
            Some("session-route")
        );
        assert!(scoped.try_recv().unwrap().route_id.is_none());
    }

    #[test]
    fn completion_during_sse_handshake_cannot_be_lost() {
        let notifications = Notifications::default();
        let (_, queue, initial) = subscribed_stream(&notifications, false, || {
            assert!(
                notifications.has_subscribers(),
                "receiver must exist before HTTP success"
            );
            notifications.publish(sample_notice());
            Ok(())
        })
        .unwrap();
        drop(initial);
        let received = queue
            .recv_timeout(std::time::Duration::from_millis(250))
            .unwrap();
        assert_eq!(received.kind, "workspace.activity");
        assert_eq!(received.session_id.as_deref(), Some("source-session"));
    }

    #[test]
    fn failed_sse_head_unsubscribes_without_leaking_a_receiver() {
        let notifications = Notifications::default();
        let failure = subscribed_stream(&notifications, false, || {
            assert!(notifications.has_subscribers());
            Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "closed connection",
            ))
        });
        assert_eq!(failure.err().unwrap().kind(), io::ErrorKind::BrokenPipe);
        assert!(!notifications.has_subscribers());
    }
}
