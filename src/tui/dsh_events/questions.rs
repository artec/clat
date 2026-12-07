use super::*;
use crate::dsh::questions::{self as api, Continued, ReplyTarget};

pub(super) enum Channel {
    Waterfall(String),
    Continued(String),
}

pub(super) struct Submission {
    request: uuid::Uuid,
    answers: Vec<Value>,
    state: State,
    seen_inbox: bool,
}

#[derive(PartialEq)]
enum State {
    Sending,
    Accepted,
    Retry,
}

impl App {
    pub(super) fn open_dsh_continued_questions(&mut self, args: &str) {
        let Some(dsh) = self.dsh.as_ref().filter(|dsh| dsh.connected) else {
            self.flash_message(UiMessage::new("tui.dsh_connecting"));
            return;
        };
        if self.pending_ask_user.is_some() || dsh.pending_question.is_some() {
            return;
        }
        let Some(session) = dsh.current_session().map(str::to_owned) else {
            return;
        };
        let mut questions = dsh.answerable_questions();
        if questions.is_empty() {
            self.flash_message(UiMessage::new("tui.dsh_questions_empty"));
        } else if args.is_empty() && questions.len() > 1 {
            self.show_dsh_question_list(questions);
        } else {
            let index = if args.is_empty() {
                Some(0)
            } else {
                args.parse::<usize>()
                    .ok()
                    .and_then(|number| number.checked_sub(1))
            };
            if let Some(index) = index.filter(|index| *index < questions.len()) {
                self.open_dsh_continued_question(session, questions.remove(index));
            } else {
                self.flash_message(UiMessage::new("tui.dsh_questions_invalid_index"));
            }
        }
    }

    fn show_dsh_question_list(&mut self, questions: Vec<Continued>) {
        use std::fmt::Write as _;
        let mut text = String::new();
        for (index, group) in questions.iter().enumerate() {
            let question = group.questions[0]["question"].as_str().unwrap_or_default();
            let label = question.lines().next().unwrap_or_default();
            let _ = writeln!(text, "/questions {}  {label}\n", index + 1);
        }
        self.layout.viewer = Some(block_viewer::Viewer::open_titled(
            self.locale.text("tui.dsh_questions_title"),
            text,
            self.conversation_scroll_from_bottom,
        ));
    }

    fn open_dsh_continued_question(&mut self, session: String, question: Continued) {
        let call = question.call_id;
        let draft = self
            .dsh
            .as_ref()
            .and_then(|dsh| dsh.late_answers.get(&call))
            .filter(|entry| entry.state == State::Retry)
            .map(|entry| entry.answers.clone());
        let Some(pending) =
            self.dsh_start_question(Channel::Continued(call), session, question.questions)
        else {
            return;
        };
        if let Some(mut answers) = draft
            && answers.len() == pending.questions.len()
            && answers
                .iter()
                .zip(&pending.questions)
                .all(|(answer, item)| answer["id"] == item["id"])
            && let Some(last) = answers.pop()
        {
            pending.index = answers.len();
            pending.answers = answers;
            let (tx, rx) = mpsc::channel();
            let mut dialog = dsh_ask_dialog(
                pending.questions[pending.index].clone(),
                pending.index,
                pending.questions.len(),
                tx,
            );
            restore_last_answer(&mut dialog, &last);
            pending.answer_rx = rx;
            self.pending_ask_user = Some(dialog);
        }
    }

    pub(super) fn submit_dsh_late_answer(
        &mut self,
        call: String,
        session: String,
        answers: Vec<Value>,
    ) {
        let Some(dsh) = self
            .dsh
            .as_mut()
            .filter(|dsh| dsh.connected && dsh.current_session() == Some(&session))
        else {
            self.flash_message(UiMessage::new("tui.dsh_connecting"));
            return;
        };
        if !dsh
            .answerable_questions()
            .iter()
            .any(|question| question.call_id == call)
        {
            self.flash_message(UiMessage::new("tui.dsh_questions_empty"));
            return;
        }
        let request = uuid::Uuid::new_v4();
        dsh.late_answers.insert(
            call.clone(),
            Submission {
                request,
                answers: answers.clone(),
                state: State::Sending,
                seen_inbox: false,
            },
        );
        dsh.send_task(DshTask::AnswerContinued {
            target: ReplyTarget {
                session,
                generation: dsh.generation,
                call_id: call,
                request,
            },
            answers,
        });
    }

    pub(super) fn handle_dsh_late_answer(
        &mut self,
        target: ReplyTarget,
        result: Result<bool, crate::dsh::client::DshApiError>,
    ) {
        let Some(dsh) = self.dsh.as_mut().filter(|dsh| {
            dsh.generation == target.generation && dsh.current_session() == Some(&target.session)
        }) else {
            return;
        };
        let Some(entry) = dsh
            .late_answers
            .get_mut(&target.call_id)
            .filter(|entry| entry.request == target.request && entry.state == State::Sending)
        else {
            return;
        };
        let message = match result {
            Ok(true) => {
                entry.state = State::Accepted;
                UiMessage::new("tui.dsh_questions_submitted")
            }
            Ok(false) => {
                dsh.late_answers.remove(&target.call_id);
                UiMessage::new("tui.dsh_questions_unavailable")
            }
            Err(error) => {
                entry.state = State::Retry;
                UiMessage::new("tui.message_error_value").arg("message", error.to_string())
            }
        };
        self.flash_message(message);
    }

    pub(super) fn sync_dsh_late_questions(&mut self) {
        let Some(dsh) = self.dsh.as_mut() else { return };
        let active = api::continued(dsh.projections.get("userQuestions"));
        let inbox = dsh.projections.get("inbox");
        dsh.late_answers.retain(|call, entry| {
            if !active.iter().any(|question| question.call_id == *call) {
                return false;
            }
            if api::reply_is_queued(inbox, call) {
                entry.seen_inbox = true;
            } else if entry.seen_inbox && inbox.is_some() {
                return false;
            }
            true
        });
        if let Some(DshPendingQuestion {
            channel: Channel::Continued(call),
            ..
        }) = &dsh.pending_question
            && (!active.iter().any(|question| question.call_id == *call)
                || api::reply_is_queued(inbox, call))
        {
            dsh.pending_question = None;
            self.pending_ask_user = None;
        }
    }
}

impl DshState {
    fn answerable_questions(&self) -> Vec<Continued> {
        let mut questions = api::continued(self.projections.get("userQuestions"));
        questions.retain(|question| {
            let call = &question.call_id;
            !api::reply_is_queued(self.projections.get("inbox"), call)
                && self
                    .late_answers
                    .get(call)
                    .is_none_or(|entry| entry.state == State::Retry)
        });
        questions
    }

    pub(super) fn retire_late_answer_requests(&mut self) {
        for entry in self.late_answers.values_mut() {
            if entry.state == State::Sending {
                entry.state = State::Retry;
            }
        }
    }
}

fn restore_last_answer(dialog: &mut PendingAskUser, answer: &Value) {
    if let Some(selected) = answer["selected"].as_array() {
        for (index, option) in dialog.question.options.iter().enumerate() {
            if selected
                .iter()
                .any(|label| label.as_str() == Some(&option.label))
            {
                if let Some(checked) = &mut dialog.checked {
                    checked.insert(index);
                } else {
                    dialog.selection = index;
                }
            }
        }
    }
    if let Some(text) = answer["custom"].as_str() {
        let mut input = InputBuffer::default();
        input.insert_str(text);
        dialog.custom = Some(input);
    }
}
