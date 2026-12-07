use super::*;
use crate::tui::popup::{truncate_display_width, wrap_dialog_line};
use serde_json::{Map, Value, json};

pub(super) struct Form {
    fields: [InputBuffer; 4],
    selected: usize,
    baseline: Option<api::Entry>,
    cwd: String,
}

impl Form {
    pub(super) fn new(session: Option<&str>, cwd: String) -> Self {
        let mut fields = std::array::from_fn(|_| InputBuffer::new(Vec::new()));
        fields[3].insert_str(
            session
                .map_or_else(|| "new_once".to_owned(), |id| format!("session {id}"))
                .as_str(),
        );
        Self {
            fields,
            selected: 0,
            baseline: None,
            cwd,
        }
    }

    pub(super) fn edit(entry: api::Entry, cwd: String) -> Self {
        let mut form = Self::new(None, cwd);
        for (buffer, value) in form.fields.iter_mut().zip([
            entry.title.clone(),
            entry.prompt.clone(),
            entry.timing_text().unwrap_or_default(),
            target_text(&entry.target),
        ]) {
            buffer.replace_all_undoable(value);
        }
        form.baseline = Some(entry);
        form
    }

    pub(super) fn key(&mut self, key: KeyEvent) {
        let buffer = &mut self.fields[self.selected];
        match key.code {
            KeyCode::Tab => self.selected = (self.selected + 1) % self.fields.len(),
            KeyCode::BackTab => {
                self.selected = (self.selected + self.fields.len() - 1) % self.fields.len()
            }
            KeyCode::Enter if key.modifiers.contains(KeyModifiers::SHIFT) => {
                if matches!(self.selected, 1 | 2) {
                    buffer.insert_str("\n");
                }
            }
            _ if super::super::keys::apply_buffer_edit_key(buffer, key) => {}
            KeyCode::Char(ch)
                if !key
                    .modifiers
                    .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
                    && !ch.is_control() =>
            {
                buffer.insert_str(ch.encode_utf8(&mut [0; 4]))
            }
            _ => {}
        }
    }

    pub(super) fn paste(&mut self, text: &str) {
        let text = if matches!(self.selected, 1 | 2) {
            text.replace("\r\n", "\n")
        } else {
            text.split_whitespace().collect::<Vec<_>>().join(" ")
        };
        self.fields[self.selected].insert_str(&text);
    }

    pub(super) fn review(&self) -> Option<Confirmation> {
        let [title, prompt, timing, target] =
            self.fields.each_ref().map(|buffer| buffer.text().trim());
        if title.is_empty() || prompt.is_empty() {
            return None;
        }
        let (label, action) = if let Some(row) = &self.baseline {
            (
                "tui.dsh_schedule_confirm_edit",
                self.update(row, title, prompt, timing, target)?,
            )
        } else {
            let action = api::Action::Create {
                title: title.into(),
                prompt: prompt.into(),
                timing: api::timing(timing)?,
                target: self.target(target)?,
            };
            ("tui.dsh_schedule_confirm_create", action)
        };
        Some(Confirmation {
            action,
            label,
            preview: vec![title.into(), timing.into(), target.into(), prompt.into()],
        })
    }

    fn update(
        &self,
        row: &api::Entry,
        title: &str,
        prompt: &str,
        timing: &str,
        target: &str,
    ) -> Option<api::Action> {
        let mut patch = Map::new();
        if title != row.title {
            patch.insert("title".into(), json!(title));
        }
        if prompt != row.prompt {
            patch.insert("prompt".into(), json!(prompt));
        }
        if !timing.is_empty() && Some(timing) != row.timing_text().as_deref() {
            patch.insert("timing".into(), api::timing(timing)?);
        }
        if target != target_text(&row.target) {
            patch.insert(
                "target".into(),
                serde_json::to_value(self.target(target)?).ok()?,
            );
        }
        (!patch.is_empty()).then(|| api::Action::Update {
            id: row.id.clone(),
            revision: row.updated_at.clone(),
            patch: Value::Object(patch),
        })
    }

    fn target(&self, text: &str) -> Option<api::Target> {
        let mut tokens = text.splitn(2, char::is_whitespace);
        let kind = tokens.next()?;
        let arg = tokens.next().map(str::trim).filter(|arg| !arg.is_empty());
        let dest = || {
            Some(api::Destination {
                cwd: arg
                    .map(str::to_owned)
                    .or_else(|| (!self.cwd.is_empty()).then(|| self.cwd.clone())),
                agent_preset: None,
            })
        };
        match kind {
            "session" => Some(api::Target::Session {
                session_id: arg?.to_owned(),
            }),
            "new_once" => Some(api::Target::NewOnce { create: dest() }),
            "new" => Some(api::Target::New { create: dest() }),
            _ => None,
        }
    }

    pub(super) fn rows(&self, locale: LocaleContext, width: usize) -> (Vec<Line<'static>>, usize) {
        let names = [
            "tui.dsh_schedule_name",
            "tui.dsh_schedule_prompt",
            "tui.dsh_schedule_timing",
            "tui.dsh_schedule_target",
        ];
        let mut rows = Vec::new();
        let mut active = 0;
        for (index, (buffer, key)) in self.fields.iter().zip(names).enumerate() {
            let mut text = clean_text(buffer.text());
            let selected = self.selected == index;
            if selected {
                active = rows.len();
                let position = clean_text(&buffer.text()[..buffer.cursor()]).len();
                text.insert(position, '▏');
            }
            let prefix = if selected { "› " } else { "  " };
            let label = locale.text(key);
            rows.push(Line::raw(truncate_display_width(
                &format!("{prefix}{label}"),
                width,
            )));
            rows.extend(
                wrap_dialog_line(Line::raw(text.replace('\n', " ↵ ")), width)
                    .into_iter()
                    .take(3),
            );
        }
        (rows, active)
    }
}

pub(super) fn target_text(target: &api::Target) -> String {
    match target {
        api::Target::Session { session_id } => format!("session {session_id}"),
        api::Target::NewOnce { create } => destination_text("new_once", create.as_ref()),
        api::Target::New { create } => destination_text("new", create.as_ref()),
    }
}

fn destination_text(kind: &str, create: Option<&api::Destination>) -> String {
    create
        .and_then(|create| create.cwd.as_ref())
        .map_or_else(|| kind.to_owned(), |cwd| format!("{kind} {cwd}"))
}

pub(super) fn clean_text(text: &str) -> String {
    text.chars()
        .map(|ch| {
            if ch.is_control() && ch != '\n' {
                ' '
            } else {
                ch
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scheduler_form_edits_only_changed_fields_with_the_original_revision() {
        let entry: api::Entry = serde_json::from_value(json!({
            "id": "fixture", "title": "Old title", "prompt": "Original prompt", "kind": "every",
            "everySeconds": 60, "scheduledAt": "2030-01-01T00:00:00Z", "updatedAt": "original",
            "status": "paused", "target": {"kind": "new_once","sessionId": "reserved", "create":{"cwd":"/project","agentPreset":"standard"}},
        })).unwrap();
        let mut form = Form::edit(entry, "/elsewhere".into());
        form.fields[0].replace_all_undoable("New title".into());
        assert!(matches!(form.review().unwrap().action,
            api::Action::Update { revision: Some(revision), patch, .. }
                if revision == "original" && patch == json!({"title":"New title"})));
    }
}
