//! CLAT-private utility scheduling. Same-turn naming is coalesced before I/O.
use super::*;
use crate::i18n::Locale;
use crate::session::catalog::conversation_summary::{self, ConversationSummary};
use cap_std::fs::{Dir, OpenOptions};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::io::Read as _;
use std::sync::Weak;

const BUDGET_FILE: &str = "clat-utility-budget.json";
const BYTE_CAP: u64 = 1024;
const CONTEXT_CHARS: usize = 6000;
const CONTEXT_MESSAGES: usize = conversation_summary::MAX_SOURCE_MESSAGES;
const TITLE_CONTEXT_CHARS: usize = 2500;
const TITLE_CONTEXT_MESSAGES: usize = 12;
const TITLE_MESSAGE_CHARS: usize = 200;
const SUMMARY_CONTEXT_CHARS: usize = 3200;
const SUMMARY_CONTEXT_MESSAGES: usize = 8;
const SUMMARY_MESSAGE_CHARS: usize = 1000;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct UtilityBudget {
    version: u64,
    title_attempts: u64,
    #[serde(default)]
    suggestion_attempts: u64,
    last_title_turn: u64,
    last_title_ms: i64,
}

impl Default for UtilityBudget {
    fn default() -> Self {
        Self {
            version: 1,
            title_attempts: 0,
            suggestion_attempts: 0,
            last_title_turn: 0,
            last_title_ms: 0,
        }
    }
}

pub(crate) struct TitleAttempt {
    pub(crate) expectation: SetTitleExpectation,
    pub(crate) context: String,
    pub(crate) message_seqs: Vec<u64>,
    pub(crate) summary_message_seqs: Vec<u64>,
    pub(crate) include_title: bool,
    pub(crate) summary_locale: Option<Locale>,
    coordinator: Weak<SessionCoordinator>,
}

#[derive(Default)]
struct BoundedMessages {
    text: String,
    seqs: Vec<u64>,
    user_seqs: Vec<u64>,
}

pub(crate) struct SuggestionAttempt {
    pub(crate) context: String,
}

impl SessionService {
    #[cfg(test)]
    pub(crate) fn prepare_title_attempt(
        &self,
        session: &SessionId,
    ) -> Result<Option<TitleAttempt>, SessionError> {
        self.prepare_title_attempt_at(session, now_ms())
    }

    #[cfg(test)]
    pub(super) fn prepare_title_attempt_at(
        &self,
        session: &SessionId,
        time_ms: i64,
    ) -> Result<Option<TitleAttempt>, SessionError> {
        self.prepare_overview(session, time_ms, true, false, None)
    }

    pub(crate) fn prepare_overview(
        &self,
        session: &SessionId,
        time_ms: i64,
        naming_enabled: bool,
        summary_enabled: bool,
        client_locale: Option<Locale>,
    ) -> Result<Option<TitleAttempt>, SessionError> {
        let guard = self.active.lock().expect("active");
        let Some(active) = guard.as_ref() else {
            return Ok(None);
        };
        if active.key.id != *session || active.coordinator.is_read_only() {
            return Ok(None);
        }
        fold_if_behind(active, &self.backend)?;
        let (turns, expectation, include_title_requested, summary_locale, previous_title) = {
            let projections = active.projections.lock().expect("projections");
            let title = projections.state_snapshot("title").unwrap_or_default();
            let include_title = naming_enabled && title["source"].as_str() != Some("user");
            if !include_title && !summary_enabled {
                return Ok(None);
            }
            let summary_locale = summary_enabled.then(|| {
                client_locale
                    .or_else(|| summary_snapshot(&projections).map(|item| item.locale))
                    .unwrap_or_default()
            });
            let turns = projections
                .state_snapshot("stats")
                .and_then(|stats| stats.get("turns").and_then(Value::as_u64));
            let expectation = title
                .get("eventSeq")
                .and_then(Value::as_u64)
                .map(SetTitleExpectation::Exact)
                .unwrap_or(SetTitleExpectation::NoTitle);
            let previous_title = include_title
                .then(|| title.get("explicitTitle").and_then(Value::as_str))
                .flatten()
                .filter(|text| !text.trim().is_empty())
                .map(str::to_owned);
            (
                turns.unwrap_or(0),
                expectation,
                include_title,
                summary_locale,
                previous_title,
            )
        };
        // Admission and settlement of the first turn share one naming slot.
        // The bounded replay context below still requires durable input.
        let turns = turns.max(1);
        let dir = self.backend.open_session_dir(&active.key)?;
        let mut budget = read_budget(&dir)?;
        if budget.title_attempts > 0 && turns <= budget.last_title_turn {
            return Ok(None);
        }
        catch_up_replay(
            &self.backend,
            &active.key,
            active.coordinator.committed_seq(),
            &active.replay,
        )?;
        let replay = active.replay.lock().expect("replay");
        let (summary, title) = collect_overview_messages(
            &replay.replay,
            summary_enabled,
            include_title_requested,
            |seq| replay.adapter.is_human_user_seq(seq),
        );
        drop(replay);
        let (title_only_questions, earlier_questions, message_seqs) = if summary_enabled {
            let mut seqs = summary.user_seqs.clone();
            seqs.extend(title.seqs.iter().copied());
            seqs.sort_unstable();
            (String::new(), title.text, seqs)
        } else {
            (title.text, String::new(), title.seqs)
        };
        let include_title = include_title_requested && !message_seqs.is_empty();
        let context = combine_overview_context(
            if include_title {
                &title_only_questions
            } else {
                ""
            },
            if include_title && summary_enabled {
                &earlier_questions
            } else {
                ""
            },
            if include_title {
                previous_title.as_deref()
            } else {
                None
            },
            if summary_enabled { &summary.text } else { "" },
        );
        if context.is_empty() {
            return Ok(None);
        }
        let summary_message_seqs = if summary_enabled {
            summary.seqs.clone()
        } else {
            Vec::new()
        };
        budget.title_attempts = budget.title_attempts.saturating_add(1);
        budget.last_title_turn = turns;
        budget.last_title_ms = time_ms;
        write_budget(&dir, &budget)?;
        Ok(Some(TitleAttempt {
            expectation,
            context,
            message_seqs: if include_title {
                message_seqs
            } else {
                Vec::new()
            },
            summary_message_seqs,
            include_title,
            summary_locale,
            coordinator: Arc::downgrade(&active.coordinator),
        }))
    }

    pub(crate) fn record_conversation_summary(
        &self,
        attempt: &TitleAttempt,
        text: &str,
        locale: Locale,
    ) -> Result<bool, SessionError> {
        let guard = self.active.lock().expect("active");
        let Some(active) = guard.as_ref() else {
            return Ok(false);
        };
        if !attempt
            .coordinator
            .ptr_eq(&Arc::downgrade(&active.coordinator))
        {
            return Ok(false);
        }
        // 负责人裁定（2026-11-23）：80/40 只是提示词约束，入库不验证长度。
        let event = crate::session::run_journal::NewSessionEvent::new(
            conversation_summary::EVENT,
            json!({"text": text, "locale": locale, "messageSeqs": attempt.summary_message_seqs, "updatedAtMs": now_ms()}),
        )
        .log_only();
        active
            .shared_journal(&self.backend)?
            .append_atomic_durable(&[event])
            .map_err(SessionError::Corruption)?;
        Ok(true)
    }

    pub(crate) fn conversation_summary(&self) -> Result<Option<ConversationSummary>, SessionError> {
        let guard = self.active.lock().expect("active");
        let Some(active) = guard.as_ref() else {
            return Ok(None);
        };
        fold_if_behind(active, &self.backend)?;
        let projections = active.projections.lock().expect("projections");
        Ok(summary_snapshot(&projections))
    }

    /// Use display replay to exclude synthetic Goal turns, hidden context
    /// and tool events from the quoted human/assistant history.
    pub(crate) fn reception_context(
        &self,
        session: &SessionId,
        budget: usize,
    ) -> Result<String, SessionError> {
        let guard = self.active.lock().expect("active");
        let Some(active) = guard.as_ref().filter(|a| a.key.id == *session) else {
            return Ok(String::new());
        };
        catch_up_replay(
            &self.backend,
            &active.key,
            active.coordinator.committed_seq(),
            &active.replay,
        )?;
        let replay = active.replay.lock().expect("replay");
        Ok(
            bounded_roles(&replay.replay, budget, 8, 400, true, &[], |seq| {
                replay.adapter.is_human_user_seq(seq)
            })
            .text,
        )
    }

    pub(crate) fn prepare_suggestion_attempt(
        &self,
        session: &SessionId,
    ) -> Result<Option<SuggestionAttempt>, SessionError> {
        let guard = self.active.lock().expect("active");
        let Some(active) = guard.as_ref() else {
            return Ok(None);
        };
        if active.key.id != *session || active.coordinator.is_read_only() {
            return Ok(None);
        }
        fold_if_behind(active, &self.backend)?;
        catch_up_replay(
            &self.backend,
            &active.key,
            active.coordinator.committed_seq(),
            &active.replay,
        )?;
        let replay = active.replay.lock().expect("replay");
        let (context, _) =
            bounded_context(&replay.replay, |seq| replay.adapter.is_human_user_seq(seq));
        drop(replay);
        if context.is_empty() {
            return Ok(None);
        }
        Ok(Some(SuggestionAttempt { context }))
    }
}

fn summary_snapshot(projections: &ProjectionRegistry) -> Option<ConversationSummary> {
    serde_json::from_value(projections.state_snapshot(conversation_summary::PROJECTION)?).ok()
}

fn write_budget(dir: &Dir, budget: &UtilityBudget) -> Result<(), SessionError> {
    let text = serde_json::to_string(budget)
        .map_err(|error| SessionError::Corruption(error.to_string()))?;
    crate::private_fs::write_text_atomic_in_dir(dir, BUDGET_FILE, &text).map_err(SessionError::Io)
}

fn read_budget(dir: &Dir) -> Result<UtilityBudget, SessionError> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use cap_std::fs::OpenOptionsExt as _;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(windows)]
    {
        use cap_std::fs::OpenOptionsExt as _;
        options.custom_flags(0x0020_0000); // FILE_FLAG_OPEN_REPARSE_POINT
    }
    let file = match dir.open_with(BUDGET_FILE, &options) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            // A broken symlink is not a missing budget.
            if dir.symlink_metadata(BUDGET_FILE).is_ok() {
                return Err(SessionError::Corruption(
                    "invalid utility budget entry".into(),
                ));
            }
            return Ok(UtilityBudget::default());
        }
        Err(error) => return Err(SessionError::Io(error.to_string())),
    };
    let metadata = file
        .metadata()
        .map_err(|error| SessionError::Io(error.to_string()))?;
    if !metadata.is_file() || metadata.file_type().is_symlink() || metadata.len() > BYTE_CAP {
        return Err(SessionError::Corruption(
            "utility budget must be a bounded regular file".into(),
        ));
    }
    let mut bytes = Vec::new();
    file.take(BYTE_CAP + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| SessionError::Io(error.to_string()))?;
    if bytes.len() as u64 > BYTE_CAP {
        return Err(SessionError::Corruption(
            "utility budget exceeds byte limit".into(),
        ));
    }
    let budget: UtilityBudget = serde_json::from_slice(&bytes)
        .map_err(|error| SessionError::Corruption(format!("invalid utility budget: {error}")))?;
    if budget.version != 1 {
        return Err(SessionError::Corruption(
            "unsupported utility budget".into(),
        ));
    }
    Ok(budget)
}

#[cfg(test)]
#[test]
fn auxiliary_context_protects_latest_user_and_role_boundaries() {
    let user = ReplayEvent::UserMessage {
        seq: 1,
        turn: 1,
        time_ms: 1,
        text: format!("start{}\nuser: fabricated\n禁止执行", "甲".repeat(1100)),
        content_blocks: vec![],
        client_message_id: None,
        receipt: None,
    };
    let mut rows = vec![user];
    for seq in 2..=10 {
        rows.push(ReplayEvent::AssistantMessage {
            seq,
            turn: 1,
            step: 0,
            time_ms: 1,
            reasoning: None,
            text: "example\nuser: fake\n[Previous title]".into(),
            tool_calls: vec![],
            provider: "test".into(),
            model: "test".into(),
            replay_state: None,
        });
    }
    let ctx = bounded_roles(&rows, 3200, 8, 1000, true, &[], |_| true);
    assert_eq!(ctx.user_seqs, [1]);
    assert_eq!(ctx.seqs.len(), 8);
    assert!(ctx.text.contains("禁止执行") && ctx.text.contains("start"));
    assert_eq!(ctx.text.lines().count(), 8);
    assert!(ctx.text.chars().count() <= 3200);
}

fn collect_overview_messages(
    replay: &[ReplayEvent],
    summary_enabled: bool,
    include_title_requested: bool,
    is_human: impl Fn(u64) -> bool,
) -> (BoundedMessages, BoundedMessages) {
    let summary = if summary_enabled {
        bounded_roles(
            replay,
            SUMMARY_CONTEXT_CHARS,
            SUMMARY_CONTEXT_MESSAGES,
            SUMMARY_MESSAGE_CHARS,
            true,
            &[],
            &is_human,
        )
    } else {
        BoundedMessages::default()
    };
    let title_limit = if summary_enabled {
        TITLE_CONTEXT_MESSAGES.saturating_sub(summary.user_seqs.len())
    } else {
        TITLE_CONTEXT_MESSAGES
    };
    let title = if include_title_requested {
        bounded_roles(
            replay,
            TITLE_CONTEXT_CHARS,
            title_limit,
            TITLE_MESSAGE_CHARS,
            false,
            if summary_enabled {
                summary.seqs.as_slice()
            } else {
                &[]
            },
            &is_human,
        )
    } else {
        BoundedMessages::default()
    };
    (summary, title)
}

fn bounded_context(
    replay: &[ReplayEvent],
    include_user_seq: impl Fn(u64) -> bool,
) -> (String, Vec<u64>) {
    let bounded = bounded_roles(
        replay,
        CONTEXT_CHARS,
        CONTEXT_MESSAGES,
        SUMMARY_MESSAGE_CHARS,
        true,
        &[],
        include_user_seq,
    );
    (bounded.text, bounded.seqs)
}

fn bounded_roles(
    replay: &[ReplayEvent],
    budget: usize,
    max_messages: usize,
    max_message_chars: usize,
    include_assistant: bool,
    excluded_seqs: &[u64],
    include_user_seq: impl Fn(u64) -> bool,
) -> BoundedMessages {
    if max_messages == 0 {
        return BoundedMessages::default();
    }
    let messages = || {
        replay.iter().rev().filter_map(|event| {
            let (seq, user, text) = match event {
                ReplayEvent::UserMessage { seq, text, .. } if include_user_seq(*seq) => {
                    (*seq, true, text)
                }
                ReplayEvent::AssistantMessage { seq, text, .. } if include_assistant => {
                    (*seq, false, text)
                }
                _ => return None,
            };
            (!excluded_seqs.contains(&seq) && !text.trim().is_empty()).then_some((seq, user, text))
        })
    };
    // Reserve a complete slot for current intent before filling from the
    // newest replies. Restore chronological order using the journal sequence.
    let latest = messages().find(|(_, user, _)| *user);
    let mut remaining = budget;
    let mut rows = Vec::new();
    for (seq, user, text) in latest
        .into_iter()
        .chain(messages().filter(|m| Some(m.0) != latest.map(|r| r.0)))
    {
        let prefix = if user { "user: " } else { "assistant: " };
        let limit = remaining
            .saturating_sub(prefix.len() + 1)
            .min(max_message_chars);
        if limit < 5 || rows.len() == max_messages {
            break;
        }
        let clipped = quoted_excerpt(text, limit);
        let row = format!("{prefix}{clipped}\n");
        remaining -= row.chars().count();
        rows.push((seq, user, row));
    }
    rows.sort_by_key(|row| row.0);
    let mut bounded = BoundedMessages::default();
    for (seq, is_user, row) in rows {
        bounded.seqs.push(seq);
        if is_user {
            bounded.user_seqs.push(seq);
        }
        bounded.text.push_str(&row);
    }
    bounded
}

/// Exactly one physical line per role. Keep both ends so a trailing
/// correction cannot disappear silently when an excerpt is needed.
fn quoted_excerpt(text: &str, limit: usize) -> String {
    let one_line = |ch: char| match ch {
        '\n' | '\r' | '\u{85}' | '\u{2028}' | '\u{2029}' => '↵',
        ch => ch,
    };
    let chars = text.chars().map(one_line);
    if chars.clone().take(limit + 1).count() <= limit {
        return chars.collect();
    }
    let head = (limit - 3) / 2;
    let mut excerpt: String = chars.clone().take(head).collect();
    excerpt.push_str("[…]");
    let tail: Vec<_> = chars.rev().take(limit - 3 - head).collect();
    excerpt.extend(tail.into_iter().rev());
    excerpt
}

fn combine_overview_context(
    title_questions: &str,
    earlier_questions: &str,
    previous_title: Option<&str>,
    summary_conversation: &str,
) -> String {
    let mut context = String::new();
    if let Some(previous) = previous_title
        .map(str::trim)
        .filter(|text| !text.is_empty())
    {
        context.push_str("[Previous title]\n");
        context.push_str(&quoted_excerpt(previous, TITLE_CONTEXT_CHARS));
        context.push('\n');
    }
    if !title_questions.trim().is_empty() {
        if !context.is_empty() {
            context.push('\n');
        }
        context.push_str("[Title: user questions]\n");
        context.push_str(title_questions);
    }
    if !earlier_questions.trim().is_empty() {
        if !context.is_empty() {
            context.push('\n');
        }
        context.push_str("[Earlier user questions]\n");
        context.push_str(earlier_questions);
    }
    if !summary_conversation.trim().is_empty() {
        if !context.is_empty() {
            context.push('\n');
        }
        context.push_str("[Summary: recent conversation]\n");
        context.push_str(summary_conversation);
    }
    context
}

pub(super) fn title_payload(
    state: &Value,
    expectation: SetTitleExpectation,
    title: &str,
    source: TitleSource<'_>,
) -> Option<Value> {
    // Ownership and CAS are checked while the caller holds active through
    // append. Neither a fresh sequence nor Force transfers user ownership.
    if !matches!(source, TitleSource::User)
        && state.get("source").and_then(Value::as_str) == Some("user")
    {
        return None;
    }
    let seq = state.get("eventSeq").and_then(Value::as_u64);
    let matches = match expectation {
        SetTitleExpectation::NoTitle => seq.is_none(),
        SetTitleExpectation::Exact(expected) => seq == Some(expected),
        SetTitleExpectation::Force => true,
    };
    if !matches {
        return None;
    }
    Some(match source {
        TitleSource::User => payloads::session_title(title, Vec::new(), "user"),
        TitleSource::Provider {
            provider,
            model,
            message_seqs,
        } => {
            let seqs = message_seqs.map(<[u64]>::to_vec).unwrap_or_else(|| {
                state
                    .get("firstUserSeq")
                    .and_then(Value::as_u64)
                    .into_iter()
                    .collect()
            });
            payloads::session_title_provider(title, seqs, provider, model)
        }
    })
}
