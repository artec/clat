use super::*;
use crate::dsh::settings::providers::CredentialRow;

/// A fresh entry only. A credential never enters the editor's undo stack,
/// normal composer, history, preview or clipboard copy path.
pub(super) struct Edit {
    pub(super) reference: String,
    pub(super) replacement: Option<String>,
}

impl Edit {
    pub(super) fn begin(row: &CredentialRow<'_>, reset: bool) -> Option<Self> {
        let status = row.status?;
        (status.writable && (!reset || status.configured)).then(|| Self {
            reference: row.reference.clone(),
            replacement: (!reset).then(String::new),
        })
    }

    pub(super) fn insert(&mut self, input: &str) {
        if let Some(replacement) = &mut self.replacement
            && !input.chars().any(char::is_control)
        {
            replacement.push_str(input);
        }
    }
}

impl Panel {
    pub(super) fn credential_key(&mut self, key: KeyEvent) -> Option<api::Action> {
        let mut editor = self.credential.take()?;
        match key.code {
            KeyCode::Esc => return None,
            KeyCode::Enter
                if self.editable()
                    && editor
                        .replacement
                        .as_ref()
                        .is_none_or(|value| !value.is_empty()) =>
            {
                return Some(api::Action::WriteCredential {
                    reference: editor.reference,
                    value: editor.replacement,
                });
            }
            KeyCode::Backspace => {
                if let Some(value) = &mut editor.replacement {
                    value.pop();
                }
            }
            KeyCode::Char(ch)
                if !key
                    .modifiers
                    .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
            {
                editor.insert(ch.encode_utf8(&mut [0; 4]));
            }
            _ => {}
        }
        self.credential = Some(editor);
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dsh::settings::providers::Credential;

    #[test]
    fn credentials_require_a_writable_reference_and_fresh_input() {
        let mut row = CredentialRow {
            provider: "Fixture",
            reference: "FIXTURE_KEY".into(),
            status: Some(Credential {
                writable: false,
                configured: true,
            }),
        };
        assert!(Edit::begin(&row, false).is_none());
        assert!(Edit::begin(&row, true).is_none());
        row.status.as_mut().unwrap().writable = true;
        let mut edit = Edit::begin(&row, false).unwrap();
        assert_eq!(edit.replacement.as_deref(), Some(""));
        edit.insert("malformed\nclipboard");
        assert_eq!(edit.replacement.as_deref(), Some(""));
        edit.insert("fixture-key");
        assert_eq!(edit.replacement.as_deref(), Some("fixture-key"));
        assert!(Edit::begin(&row, true).unwrap().replacement.is_none());
    }
}
