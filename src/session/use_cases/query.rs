//! Query-only port: no writable handle, repair or session selection operations.
use super::*;
pub(crate) struct QueryReader {
    backend: Arc<JsonlBackend>,
    sessions: std::sync::Weak<SessionService>,
}
impl SessionService {
    /// Best-effort presentation only. A missing checkpoint never triggers a replay.
    pub(crate) fn checkpoint_excerpt(&self, key: &SessionKey) -> Option<String> {
        let header = self.backend.header_snapshot(key).ok()?;
        let record = self.checkpoints.load(key)?;
        if !record.identity_matches(&CheckpointIdentity::of(&header)) {
            return None;
        }
        record.conversation_excerpt()
    }

    pub(crate) fn query_reader(self: &Arc<Self>) -> QueryReader {
        QueryReader {
            backend: self.backend.clone(),
            sessions: Arc::downgrade(self),
        }
    }
}
impl QueryReader {
    pub(crate) fn attachment(
        &self,
        key: &SessionKey,
        descriptor: &crate::message::AttachmentDescriptor,
    ) -> Result<Vec<u8>, SessionError> {
        let dir = self.backend.open_session_dir(key)?;
        let (bytes, length) = crate::session::attachments::AttachmentStore::read_session_blob(
            &dir,
            &descriptor.attachment_id,
        )
        .map_err(|e| SessionError::NotFound(e.to_string()))?;
        if descriptor.bytes != length
            || !crate::media::media_type_matches_bytes(&descriptor.media_type, &bytes)
            || crate::media::image_dimensions_bytes(&bytes)
                != Some((descriptor.width, descriptor.height))
        {
            return Err(SessionError::NotFound(
                "Attachment metadata does not match stored bytes".into(),
            ));
        }
        Ok(bytes)
    }

    pub(crate) fn list(
        &self,
        project: &ProjectKey,
    ) -> Result<Vec<(SessionKey, SessionHeader, String)>, SessionError> {
        self.backend.query_snapshots(project).map(|rows| {
            rows.into_iter()
                .map(|(k, h, r)| (k, h, r.cache_token().into()))
                .collect()
        })
    }
    pub(crate) fn visit(
        &self,
        key: &SessionKey,
        visitor: &mut dyn FnMut(&SessionEvent) -> Result<(), String>,
    ) -> Result<SessionHeader, SessionError> {
        self.backend.visit_from(key, 0, visitor)
    }
    pub(crate) fn visit_job_events(
        &self,
        key: &SessionKey,
        visitor: &mut dyn FnMut(&SessionEvent) -> Result<(), String>,
    ) -> Result<(SessionHeader, String), SessionError> {
        self.backend
            .visit_job_events(key, visitor)
            .map(|(header, rev)| (header, rev.cache_token().to_owned()))
    }
    pub(crate) fn revision(&self, key: &SessionKey) -> Result<String, SessionError> {
        self.backend
            .query_revision(key)
            .map(|r| r.cache_token().to_owned())
    }
    pub(crate) fn current(&self) -> Option<SessionKey> {
        let sessions = self.sessions.upgrade()?;
        sessions
            .active
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_ref()
            .map(|s| s.key.clone())
    }
}
