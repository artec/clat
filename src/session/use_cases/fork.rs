//! Materialize a completed conversation prefix in a different project bucket.
use super::*;
use crate::session::catalog::{ReplayKind, event_spec};
use crate::session::event::SurfaceOp;
use std::collections::{BTreeMap, HashSet};

const LINEAGE_FILE: &str = "clat-worktree-fork.json";

fn boundary(events: &[SessionEvent]) -> Result<String, SessionError> {
    use sha2::{Digest, Sha256};
    let bytes = serde_json::to_vec(events).map_err(|e| SessionError::Corruption(e.to_string()))?;
    Ok(format!("{:x}", Sha256::digest(bytes)))
}

impl SessionService {
    pub(crate) fn has_worktree_target(&self, key: &SessionKey) -> Result<bool, SessionError> {
        match self.backend.header_snapshot(key) {
            Ok(_) => Ok(true),
            Err(SessionError::NotFound(_)) => Ok(false),
            Err(e) => Err(e),
        }
    }

    pub(crate) fn completed_boundary(&self, source: &SessionKey) -> Result<String, SessionError> {
        let (_, events) = self.backend.read_committed(source)?;
        boundary(&fork_prefix(events)?)
    }

    pub(crate) fn handoff_worktree(
        &self,
        source: &SessionKey,
        target: SessionKey,
        boundary: &str,
        lineage: String,
    ) -> Result<(), SessionError> {
        if source.project == target.project || source.id == target.id || boundary.is_empty() {
            return Err(SessionError::Conflict(target.id.to_string()));
        }
        self.materialize_completed_fork(
            source,
            target,
            Some(("clat-worktree-handoff.json", lineage)),
            Some(boundary),
        )
    }

    pub(crate) fn continue_worktree(
        &self,
        source: &SessionKey,
        target: SessionKey,
        expected: &str,
    ) -> Result<(), SessionError> {
        if source.project == target.project || source.id == target.id || expected.is_empty() {
            return Err(SessionError::Conflict(target.id.to_string()));
        }
        let lineage=serde_json::json!({"sourcePath":source.project.header_cwd,"sourceSession":source.id,"boundary":expected}).to_string();
        self.materialize_completed_fork(
            source,
            target,
            Some((LINEAGE_FILE, lineage)),
            Some(expected),
        )
    }

    pub(crate) fn fork_worktree_session(
        &self,
        source: &SessionKey,
        target: SessionKey,
    ) -> Result<(), SessionError> {
        if source.project == target.project || source.id == target.id {
            return Err(SessionError::Conflict(target.id.to_string()));
        }
        let lineage = serde_json::json!({
            "sourcePath":source.project.header_cwd, "sourceSession":source.id,
        })
        .to_string();
        self.materialize_completed_fork(source, target, Some((LINEAGE_FILE, lineage)), None)
    }

    /// Copy the completed-turn prefix into a new session in the same workspace.
    /// The source session is not modified.
    pub(crate) fn fork_workspace_session(
        &self,
        source: &SessionKey,
        target: SessionKey,
    ) -> Result<(), SessionError> {
        if source.project != target.project || source.id == target.id {
            return Err(SessionError::Conflict(target.id.to_string()));
        }
        if self.backend.header_snapshot(&target).is_ok() {
            return Err(SessionError::Conflict(target.id.to_string()));
        }
        self.materialize_completed_fork(source, target, None, None)
    }

    fn materialize_completed_fork(
        &self,
        source: &SessionKey,
        target: SessionKey,
        lineage: Option<(&str, String)>,
        expected: Option<&str>,
    ) -> Result<(), SessionError> {
        if let Some((file, expected)) = &lineage {
            match self.backend.header_snapshot(&target) {
                Ok(_) => {
                    let dir = self.backend.open_session_dir(&target)?;
                    return check_lineage(&dir, expected, file, &target.id);
                }
                Err(SessionError::NotFound(_)) => {}
                Err(error) => return Err(error),
            }
        }
        let (original, events) = self.backend.read_committed(source)?;
        if original.version != crate::session::compat::SESSION_FORMAT_VERSION || original.is_seeded
        {
            return Err(SessionError::UnsupportedFormat(
                "update the source conversation before forking".into(),
            ));
        }
        let events = fork_prefix(events)?;
        if let Some(expected) = expected
            && boundary(&events)? != expected
        {
            return Err(SessionError::Conflict(target.id.to_string()));
        }
        let header = SessionHeader::new(
            target.id.clone(),
            target.project.header_cwd.clone(),
            now_ms(),
        );
        crate::session::admission::admit_events_for_version(&events, header.version)
            .map_err(|error| SessionError::Corruption(error.to_string()))?;
        crate::session::surface::Surface::fold(&events).map_err(SessionError::Corruption)?;
        let dir = self.backend.create_session_dir(&target)?;
        if let Some((file, expected)) = &lineage
            && crate::private_fs::write_text_new_atomic_in_dir(&dir, file, expected).is_err()
        {
            check_lineage(&dir, expected, file, &target.id)?;
        }
        self.copy_fork_attachments(source, &target, &events)?;
        let prepared = self.backend.create(target, header)?;
        self.backend
            .append_batch(prepared, 0, &events)
            .map_err(|error| match error {
                crate::session::persistence::AppendFailure::NotCommitted { error, session } => {
                    self.backend.abandon_unpublished(*session);
                    SessionError::Io(error)
                }
                crate::session::persistence::AppendFailure::Unknown { error } => {
                    SessionError::CommitOutcomeUnknown(error)
                }
            })?;
        Ok(())
    }

    fn copy_fork_attachments(
        &self,
        source: &SessionKey,
        target: &SessionKey,
        events: &[SessionEvent],
    ) -> Result<(), SessionError> {
        let mut ids = HashSet::new();
        for event in events {
            collect_event_attachment_ids(event, &mut ids);
        }
        if ids.is_empty() {
            return Ok(());
        }
        let source = self.backend.open_session_dir(source)?;
        let target_dir = self.backend.create_session_dir(target)?;
        let path = crate::session::path_layout::session_dir(
            self.backend.root_path(),
            target.project.header_cwd.as_deref(),
            &target.id,
        )
        .join("attachments");
        let destination =
            crate::session::attachments::AttachmentStore::open_in_session(&target_dir, path)
                .map_err(|error| SessionError::Io(error.to_string()))?;
        for id in ids {
            let copied = crate::session::attachments::AttachmentStore::copy_verified_blob(
                &source,
                &destination,
                &id,
            );
            // A missing historical blob remains unavailable in both conversations.
            if let Err(error) = copied
                && error.kind() != std::io::ErrorKind::NotFound
            {
                return Err(SessionError::Io(error.to_string()));
            }
        }
        Ok(())
    }
}

fn check_lineage(
    dir: &cap_std::fs::Dir,
    expected: &str,
    file: &str,
    id: &SessionId,
) -> Result<(), SessionError> {
    match crate::private_fs::read_private_text(dir, file, 32 * 1024).map_err(SessionError::Io)? {
        Some(lineage) if lineage == expected => Ok(()),
        _ => Err(SessionError::Conflict(id.to_string())),
    }
}

fn fork_prefix(events: Vec<SessionEvent>) -> Result<Vec<SessionEvent>, SessionError> {
    let end = events
        .iter()
        .rposition(|event| {
            event_spec(&event.event_type).is_some_and(|spec| spec.replay == ReplayKind::TurnEnd)
        })
        .ok_or_else(|| SessionError::NotFound("no completed conversation turn".into()))?;
    let mut sequences = BTreeMap::new();
    let mut copied = Vec::new();
    let limit = events
        .iter()
        .enumerate()
        .skip(end + 1)
        .find_map(|(index, event)| {
            event_spec(&event.event_type)
                .is_some_and(|spec| spec.replay == ReplayKind::TurnStart)
                .then_some(index)
        })
        .unwrap_or(events.len());
    for (index, mut event) in events.into_iter().take(limit).enumerate() {
        if !keep_event(&event) || (index > end && !keep_maintenance(&event)) {
            continue;
        }
        if event_spec(&event.event_type).is_some_and(|spec| spec.replay == ReplayKind::UserMessage)
            && let Some(data) = event.data.as_object_mut()
        {
            // Admission receipts belong to one original selection and queue.
            for key in ["clientMessageId", "requestDigest"] {
                data.remove(key);
            }
        }
        rewrite_legacy_image_references(&mut event)?;
        let seq = copied.len() as u64;
        sequences.insert(event.seq, seq);
        event.seq = seq;
        if let Some(sources) = &mut event.source_event_seqs {
            *sources = sources
                .iter()
                .filter_map(|source| sequences.get(source).copied())
                .collect();
            if sources.is_empty() && event.event_type != "assistant/message" {
                event.source_event_seqs = None;
            }
        }
        remap_references(&mut event, &sequences)?;
        copied.push(event);
    }
    Ok(copied)
}

fn keep_event(event: &SessionEvent) -> bool {
    let Some(spec) = event_spec(&event.event_type) else {
        return false;
    };
    spec.surface
        || matches!(
            spec.replay,
            ReplayKind::TurnStart | ReplayKind::TurnEnd | ReplayKind::ToolCall
        )
        || matches!(event.event_type.as_str(), "step/start" | "step/end")
        || keep_maintenance(event)
}

fn keep_maintenance(event: &SessionEvent) -> bool {
    crate::session::catalog::is_context_checkpoint(event)
        || event_spec(&event.event_type).is_some_and(|spec| spec.replay == ReplayKind::Compaction)
        || matches!(
            event.event_type.as_str(),
            "session/title" | "compaction/prune" | "image/offload"
        )
}

fn remap_references(
    event: &mut SessionEvent,
    sequences: &BTreeMap<u64, u64>,
) -> Result<(), SessionError> {
    let map_seq = |seq: u64| {
        sequences
            .get(&seq)
            .copied()
            .ok_or_else(|| SessionError::Corruption(format!("missing fork reference {seq}")))
    };
    if let Some(SurfaceOp::Replace { start, end }) = &mut event.surface_op {
        *start = map_seq(*start)?;
        *end = map_seq(*end)?;
    }
    if matches!(
        event.event_type.as_str(),
        "compaction/prune" | "compaction/summary"
    ) {
        for field in ["start", "end"] {
            let seq = event.data["shadowedRange"][field]
                .as_u64()
                .unwrap_or(u64::MAX);
            event.data["shadowedRange"][field] = map_seq(seq)?.into();
        }
        if let Some(shadowed) = event.data["shadowedSeqs"].as_array_mut() {
            for seq in shadowed {
                *seq = map_seq(seq.as_u64().unwrap_or(u64::MAX))?.into();
            }
        }
    }
    if event.event_type == "session/title"
        && let Some(messages) = event.data["messageSeqs"].as_array_mut()
    {
        messages.retain_mut(|seq| {
            let Some(new_seq) = seq.as_u64().and_then(|seq| sequences.get(&seq).copied()) else {
                return false;
            };
            *seq = new_seq.into();
            true
        });
    }
    if event.event_type == "image/offload"
        && let Some(targets) = event.data["targets"].as_array_mut()
    {
        for target in targets {
            target["seq"] = map_seq(target["seq"].as_u64().unwrap_or(u64::MAX))?.into();
        }
    }
    Ok(())
}

fn rewrite_legacy_image_references(event: &mut SessionEvent) -> Result<(), SessionError> {
    let pointer = match event_spec(&event.event_type).map(|spec| spec.replay) {
        Some(ReplayKind::UserMessage) => "/content",
        Some(ReplayKind::AssistantMessage | ReplayKind::ToolResult) => "/message/content",
        _ => return Ok(()),
    };
    normalize_image_refs(event.data.pointer_mut(pointer))
}

fn normalize_image_refs(content: Option<&mut Value>) -> Result<(), SessionError> {
    let Some(blocks) = content.and_then(Value::as_array_mut) else {
        return Ok(());
    };
    for block in blocks {
        match block["type"].as_str() {
            Some("image") if block.get("path").is_some() => {
                if block.get("attachmentId").and_then(Value::as_str).is_none() {
                    return Err(SessionError::UnsupportedFormat(
                        "legacy path-only attachment".into(),
                    ));
                }
                if let Some(block) = block.as_object_mut() {
                    block.remove("path");
                }
            }
            Some("tool-result") => normalize_image_refs(block.get_mut("content"))?,
            _ => {}
        }
    }
    Ok(())
}
