use super::*;
use crate::dsh::references::Matches;

impl App {
    pub(super) fn invalidate_dsh_file_references(&mut self) {
        if let Some(dsh) = &mut self.dsh {
            dsh.file_reference_request = None;
            self.p1.file_picker.close();
        }
    }

    pub(in crate::tui) fn request_dsh_file_references(&mut self) {
        let seq = self.p1.file_picker.request_seq;
        let query = self.p1.file_picker.query.clone();
        let quoted = self.p1.file_picker.dsh_quoted;
        let Some(dsh) = self
            .dsh
            .as_mut()
            .filter(|dsh| dsh.connected && dsh.is_typert())
        else {
            self.apply_file_search_results(seq, Err(self.locale.text("tui.host_offline").into()));
            return;
        };
        let Some(session) = dsh.current_session().map(str::to_owned) else {
            self.apply_file_search_results(seq, Err(self.locale.text("tui.dsh_no_session").into()));
            return;
        };
        self.p1.file_picker.loading = true;
        if dsh.file_reference_request.is_some() {
            return;
        }
        dsh.file_reference_request = Some(seq);
        let generation = dsh.generation;
        let events = dsh.events.clone();
        let client = negotiated_client(dsh.port, dsh.era, dsh.cookie.as_deref());
        std::thread::spawn(move || {
            let result = crate::dsh::references::matches(&client, &session, &query, quoted);
            let _ = events.send(DshEvent::Reply(TaskReply::FileReferences {
                generation,
                session,
                seq,
                result,
            }));
        });
    }

    pub(super) fn dsh_file_references_loaded(
        &mut self,
        session: &str,
        generation: u64,
        seq: u64,
        result: Matches,
    ) {
        let Some(dsh) = self.dsh.as_mut() else { return };
        if dsh.generation != generation || dsh.file_reference_request != Some(seq) {
            return;
        }
        dsh.file_reference_request = None;
        if !self.p1.file_picker.open {
            return;
        }
        if dsh.current_session() != Some(session) || self.p1.file_picker.request_seq != seq {
            self.request_dsh_file_references();
            return;
        }
        self.p1.file_picker.dsh_sessions = result.sessions;
        match result.files {
            Ok(paths) => {
                self.p1.file_picker.loading = false;
                self.p1.file_picker.candidates = paths;
            }
            Err(error) => self.apply_file_search_results(seq, Err(error.to_string())),
        }
    }
}
