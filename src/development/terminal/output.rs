use super::*;
use base64::Engine;
const RING: usize = 2 * 1024 * 1024;
impl Output {
    fn push(&mut self, bytes: &[u8]) -> Vec<u8> {
        self.screen.process(bytes);
        let report = super::queries::QueryReport::from_screen(self.screen.screen());
        let replies = self.queries.feed(bytes, &report);
        self.bytes.extend(bytes);
        self.end += bytes.len() as u64;
        while self.bytes.len() > RING {
            self.bytes.pop_front();
            self.offset += 1;
        }
        replies
    }
}
impl Entry {
    pub(super) fn has_pending_or_retained_output(&self) -> Result<bool, String> {
        if !self.output_done.load(Ordering::SeqCst) {
            return Ok(true);
        }
        let output = self.output.lock().map_err(|_| "terminal_busy")?;
        Ok(output.end > 0)
    }

    pub(super) fn append(&self, bytes: &[u8]) {
        let replies = {
            let mut output = self.output.lock().expect("terminal output");
            output.push(bytes)
        };
        self.notify_output();
        if !replies.is_empty() {
            let _ = self.input.try_send(replies);
        }
    }
    /// Wake output pollers (SSE stream loops). Notification happens after the
    /// output lock is released so a woken reader never blocks on the appender.
    pub(super) fn notify_output(&self) {
        self.output_signal.notify_all();
    }
}
impl Terminals {
    /// Block until `offset` is stale (new bytes exist), the terminal stream
    /// ended, or `timeout` elapses. Pure wait: no JSON is built here, so an
    /// idle stream costs four wakeups per second instead of a poll loop.
    pub(in crate::development) fn wait_for_output(
        &self,
        id: &str,
        offset: u64,
        timeout: Duration,
    ) -> Result<(), String> {
        let entry = self.entry(id)?;
        let output = entry.output.lock().map_err(|_| "terminal_busy")?;
        let (guard, _wait) = entry
            .output_signal
            .wait_timeout_while(output, timeout, |state| {
                state.end == offset
                    && !entry.output_done.load(Ordering::SeqCst)
                    && !entry.closed.load(Ordering::SeqCst)
            })
            .map_err(|_| "terminal_busy")?;
        drop(guard);
        Ok(())
    }
    pub(in crate::development) fn output(&self, id: &str, offset: u64) -> Result<Value, String> {
        let entry = self.entry(id)?;
        let lease = entry.control.lock().map_err(|_| "terminal_busy")?.lease;
        let output = entry.output.lock().map_err(|_| "terminal_busy")?;
        let resync = offset < output.offset || offset > output.end;
        let bytes: Vec<u8> = if resync {
            output.screen.screen().state_formatted()
        } else {
            output
                .bytes
                .iter()
                .skip((offset - output.offset) as usize)
                .take(64 * 1024)
                .copied()
                .collect()
        };
        let end = if resync {
            output.end
        } else {
            offset + bytes.len() as u64
        };
        Ok(
            json!({"id":id,"offset":end,"reset":resync,"truncated":resync,"data":base64::engine::general_purpose::STANDARD.encode(bytes),"ended":entry.closed.load(Ordering::SeqCst)&&entry.output_done.load(Ordering::SeqCst)&&end==output.end,"lease":lease}),
        )
    }
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;

    #[test]
    fn output_answers_a_cursor_query_from_the_screen_it_just_updated() {
        let mut output = super::super::Output {
            bytes: VecDeque::new(),
            offset: 0,
            end: 0,
            screen: vt100::Parser::new(24, 80, 0),
            queries: super::super::queries::QueryScanner::default(),
        };
        assert_eq!(output.push(b"\x1b[5;7H\x1b[6n"), b"\x1b[5;7R");
        assert_eq!(
            output.bytes.iter().copied().collect::<Vec<_>>(),
            b"\x1b[5;7H\x1b[6n"
        );
    }
}
