use super::*;

impl App {
    pub(in crate::tui) fn dsh_search_sessions(&mut self, request: uuid::Uuid, query: String) {
        let sent = self
            .dsh
            .as_ref()
            .filter(|dsh| dsh.connected)
            .is_some_and(|dsh| {
                dsh.tasks
                    .send(DshTask::SearchSessions {
                        generation: dsh.generation,
                        request,
                        query,
                    })
                    .is_ok()
            });
        if !sent && let Some(picker) = &mut self.session_picker {
            picker.accept_dsh_search(request, Err(false));
        }
    }

    pub(super) fn dsh_session_search_reply(
        &mut self,
        generation: u64,
        request: uuid::Uuid,
        result: Result<crate::dsh::files::SearchResults, crate::dsh::client::DshApiError>,
    ) {
        if self
            .dsh
            .as_ref()
            .is_some_and(|dsh| dsh.connected && dsh.generation == generation)
            && let Some(picker) = &mut self.session_picker
        {
            picker.accept_dsh_search(
                request,
                result.map_err(|error| error.code == "session/search-disabled"),
            );
        }
    }
}
