use super::*;

#[derive(Clone, Copy, Debug)]
pub(crate) enum Field {
    Cwd,
    Env,
    Headers,
    StartupTimeout,
    ToolTimeout,
    CloseTimeout,
    Reconnect,
}

impl Field {
    pub(crate) fn available(http: bool) -> Vec<Self> {
        let mut fields = if http {
            vec![Self::Headers]
        } else {
            vec![Self::Cwd, Self::Env]
        };
        fields.extend([
            Self::StartupTimeout,
            Self::ToolTimeout,
            Self::CloseTimeout,
            Self::Reconnect,
        ]);
        fields
    }

    pub(crate) fn key(self) -> &'static str {
        match self {
            Self::Cwd => "cwd",
            Self::Env => "env",
            Self::Headers => "headers",
            Self::StartupTimeout => "startupTimeoutMs",
            Self::ToolTimeout => "toolCallTimeoutMs",
            Self::CloseTimeout => "closeTimeoutMs",
            Self::Reconnect => "reconnect",
        }
    }

    pub(crate) fn is_map(self) -> bool {
        matches!(self, Self::Env | Self::Headers)
    }

    fn operations(self, path: Vec<String>, value: Value) -> Option<Vec<(Vec<String>, Operation)>> {
        if value.is_null() {
            return Some(vec![(path, Operation::Unset)]);
        }
        if self.is_map() {
            let fields = value.as_object()?;
            return fields
                .iter()
                .map(|(key, value)| {
                    let mut path = path.clone();
                    path.push(key.clone());
                    let operation = if value.is_null() {
                        Operation::Unset
                    } else {
                        Operation::Set(json!(value.as_str()?))
                    };
                    Some((path, operation))
                })
                .collect();
        }
        let valid = match self {
            Self::Cwd => value.is_string(),
            Self::Reconnect => value.is_object(),
            _ => value.as_u64().is_some_and(|ms| ms > 0),
        };
        valid.then(|| vec![(path, Operation::Set(value))])
    }
}

impl Config {
    pub(crate) fn revision(&self) -> u64 {
        self.namespace.revision
    }

    pub(crate) fn advanced_value(&self, name: &str, field: Field) -> Option<&Value> {
        self.namespace
            .value
            .get("servers")?
            .get(name)?
            .get(field.key())
    }

    pub(crate) fn advanced_edit(
        &self,
        name: &str,
        revision: u64,
        field: Field,
        value: Value,
    ) -> Option<Action> {
        let path = vec!["servers".into(), name.into(), field.key().into()];
        let changes = field.operations(path, value)?;
        if !self.writable || self.revision() != revision || changes.is_empty() {
            return None;
        }
        Some(Action::Edit {
            name: name.into(),
            revision,
            edit: Edit::Advanced(changes),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn advanced_map_patches_single_entries_without_replacing_siblings() {
        let path = vec!["servers".into(), "test".into(), "headers".into()];
        let operations = Field::Headers
            .operations(
                path.clone(),
                json!({
                    "Authorization": "Bearer ${credential:fixture}",
                    "X-Old": null,
                }),
            )
            .unwrap();
        assert!(
            matches!(&operations[0], (key, Operation::Set(value)) if key == &["servers", "test", "headers", "Authorization"] && value == "Bearer ${credential:fixture}")
        );
        assert!(
            matches!(&operations[1], (key, Operation::Unset) if key == &["servers", "test", "headers", "X-Old"])
        );
        assert!(
            Field::Headers
                .operations(path, json!({"X-Test":1}))
                .is_none()
        );
    }
}
