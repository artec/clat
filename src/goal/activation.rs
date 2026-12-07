use super::*;

/// Whether the local /goal command can request an interactive run.
pub fn command_starts_goal(command: &str) -> bool {
    let mut words = command.split_whitespace();
    if words.next() != Some("/goal") {
        return false;
    }
    match words.next() {
        Some("create") => words.any(|word| word == "--run"),
        None | Some("show" | "pause" | "complete" | "cancel" | "clear" | "edit") => false,
        Some(_) => true,
    }
}

impl GoalService {
    pub fn resume(&self, expected_revision: u64) -> Result<GoalView, String> {
        self.resume_with_activation(expected_revision, false)
    }

    pub(crate) fn resume_armed(&self, expected_revision: u64) -> Result<GoalView, String> {
        self.resume_with_activation(expected_revision, true)
    }

    fn resume_with_activation(
        &self,
        expected_revision: u64,
        arm: bool,
    ) -> Result<GoalView, String> {
        self.transition_with_activation(expected_revision, "resume", arm, |state| {
            if !matches!(
                state.phase,
                GoalPhase::Active | GoalPhase::Paused | GoalPhase::Blocked
            ) {
                return Err("a complete goal cannot be resumed".into());
            }
            state.phase = GoalPhase::Active;
            state.blocked_reason = None;
            Ok(false)
        })
    }
    pub(crate) fn pending_birth_events(&self) -> Result<Vec<NewSessionEvent>, String> {
        if self.sessions.active_id().is_some() {
            return Ok(Vec::new());
        }
        let live = self.live.lock().map_err(|_| "goal lock poisoned")?;
        Ok(live
            .pending_events
            .iter()
            .cloned()
            .map(|payload| NewSessionEvent::new("goal/change", payload))
            .collect())
    }

    pub(crate) fn materialized(&self, session: &SessionId) -> Result<(), String> {
        let mut live = self.live.lock().map_err(|_| "goal lock poisoned")?;
        let pending_armed = live
            .armed_session
            .as_ref()
            .is_some_and(|id| id.as_str() == "__pending_goal__");
        live.pending = None;
        live.pending_events.clear();
        live.armed_session = pending_armed.then(|| session.clone());
        Ok(())
    }

    pub(super) fn transition_with_activation(
        &self,
        expected_revision: u64,
        operation: &str,
        explicitly_arm: bool,
        mutate: impl FnOnce(&mut GoalState) -> Result<bool, String>,
    ) -> Result<GoalView, String> {
        let _lane = self
            .write_lane
            .lock()
            .map_err(|_| "goal write lock poisoned")?;
        let current = self.current()?.ok_or("no current goal")?;
        require_revision(&current.state, expected_revision)?;
        let was_armed = current.armed;
        if explicitly_arm && was_armed {
            return Err("goal is already active and armed".into());
        }
        let mut state = current.state;
        // Mutations may preserve an existing explicit arm, but no model-facing
        // progress path may manufacture one. This distinction is what keeps an
        // ordinary user run from silently turning into goal continuation.
        let preserve_arm = mutate(&mut state)?;
        let armed = explicitly_arm || (preserve_arm && was_armed);
        state.revision = state
            .revision
            .checked_add(1)
            .ok_or("goal revision exhausted")?;
        state.updated_at = state.updated_at.max(crate::session::event::now_ms());
        if let Some(session) = self.sessions.active_id() {
            self.append_snapshot(operation, &state)?;
            self.set_armed(session, armed)?;
        } else {
            let mut live = self.live.lock().map_err(|_| "goal lock poisoned")?;
            live.pending = Some(state.clone());
            live.pending_events
                .push(snapshot_payload(operation, &state));
            live.armed_session = armed.then(|| SessionId::new("__pending_goal__"));
        }
        Ok(GoalView { state, armed })
    }
}
