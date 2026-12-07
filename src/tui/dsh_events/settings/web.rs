use super::*;
use crate::dsh::settings::web::{API_NS, Field, LEGACY_NS, SELECTION_NS};

impl Panel {
    pub(super) fn fields(&self, section: &api::Namespace) -> Vec<api::Field> {
        let mut fields = section.fields();
        if self.scope == Scope::Web {
            fields.retain(|field| Field::from_path(&section.ns, &field.path).is_some());
        }
        fields
    }

    pub(super) fn setting_text(
        &self,
        section: &api::Namespace,
        field: &api::Field,
        locale: LocaleContext,
    ) -> String {
        if let Some(control) = self.web_control(section, field) {
            if control.billing_locked(section) {
                return locale.text("tui.dsh_web_override").into();
            }
            if control.is_provider() || self.web_choices(control).is_some() {
                return self.web_choice_label(control, field.value.as_str(), locale);
            }
            if control == Field::BaseUrl && field.value.as_str() == Some("") {
                return locale.text("tui.dsh_web_inherited").into();
            }
        }
        super::panel::field_text(field, locale)
    }

    pub(super) fn web_control(
        &self,
        section: &api::Namespace,
        field: &api::Field,
    ) -> Option<Field> {
        Field::from_path(&section.ns, &field.path)
    }

    pub(super) fn move_web_choice(&mut self, forward: bool) {
        let Some(draft) = &self.draft else { return };
        let Some(section) = self.section() else {
            return;
        };
        let Some(field) = Field::from_path(&section.ns, &draft.path) else {
            return;
        };
        let Some(values) = self.web_choices(field) else {
            return;
        };
        if let Some(Draft {
            change: Change::WebChoice(id),
            ..
        }) = &mut self.draft
        {
            let index = values.iter().position(|value| value == id).unwrap_or(0);
            let next = if forward {
                index + 1
            } else {
                index.saturating_sub(1)
            };
            if let Some(value) = values.get(next) {
                id.clone_from(value);
            }
        }
    }

    pub(super) fn web_choices(&self, field: Field) -> Option<Vec<Option<String>>> {
        match field {
            Field::Search | Field::Fetch => {
                let providers = self.web.as_ref()?.providers(field);
                Some(
                    std::iter::once(None)
                        .chain(providers.iter().map(|row| Some(row.id.clone())))
                        .collect(),
                )
            }
            Field::SearchBilling | Field::FetchBilling => Some(
                ["auto", "account", "api-key"]
                    .into_iter()
                    .map(|id| Some(id.into()))
                    .collect(),
            ),
            _ => None,
        }
    }

    pub(super) fn web_choice_label(
        &self,
        field: Field,
        id: Option<&str>,
        locale: LocaleContext,
    ) -> String {
        if !field.is_provider() {
            return billing_value(id, locale);
        }
        let Some(id) = id else {
            return locale.text("tui.dsh_web_inherited").into();
        };
        let Some(directory) = &self.web else {
            return id.into();
        };
        if let Some(provider) = directory.providers(field).iter().find(|row| row.id == id) {
            return provider
                .title
                .clone()
                .unwrap_or_else(|| provider.id.clone());
        }
        locale.render(&UiMessage::new("tui.dsh_web_provider_missing").arg("name", id))
    }
}

fn billing_value(id: Option<&str>, locale: LocaleContext) -> String {
    let key = match id {
        Some("account") => "tui.dsh_web_billing_account",
        Some("api-key") => "tui.dsh_web_billing_api_key",
        _ => "tui.dsh_web_billing_auto",
    };
    locale.text(key).into()
}

pub(super) fn billing_operation(
    field: Field,
    value: Option<String>,
    base: &Value,
) -> api::Operation {
    let inherited = base
        .as_str()
        .or_else(|| (!field.is_provider()).then_some("auto"));
    match value {
        Some(value) if Some(value.as_str()) != inherited => {
            api::Operation::Set(Value::String(value))
        }
        _ => api::Operation::Unset,
    }
}

pub(super) fn section_label<'a>(ns: &'a str, locale: LocaleContext) -> &'a str {
    let key = match ns {
        SELECTION_NS => "tui.dsh_web_providers",
        API_NS => "tui.dsh_web_api",
        LEGACY_NS => "tui.dsh_web_messages",
        _ => return ns,
    };
    locale.text(key)
}

pub(super) fn field_label(field: Field, locale: LocaleContext) -> &'static str {
    locale.text(match field {
        Field::Search => "tui.dsh_web_search",
        Field::Fetch => "tui.dsh_web_fetch",
        Field::SearchBilling => "tui.dsh_web_search_billing",
        Field::FetchBilling => "tui.dsh_web_fetch_billing",
        Field::Count => "tui.dsh_web_count",
        Field::BaseUrl => "tui.dsh_web_messages_url",
        Field::MaxUses => "tui.dsh_web_max_uses",
    })
}

pub(super) fn web_namespace(ns: &str) -> bool {
    matches!(ns, SELECTION_NS | API_NS | LEGACY_NS)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dsh::settings::web::Directory;
    use serde_json::json;

    #[test]
    fn selecting_composition_default_removes_only_the_override() {
        assert!(matches!(
            billing_operation(Field::Search, Some("deepseek".into()), &json!("deepseek")),
            api::Operation::Unset
        ));
        assert!(matches!(
            billing_operation(Field::FetchBilling, Some("auto".into()), &Value::Null),
            api::Operation::Unset
        ));
        assert!(
            matches!(billing_operation(Field::Fetch, Some("http".into()), &Value::Null), api::Operation::Set(Value::String(id)) if id == "http")
        );
    }

    #[test]
    fn endpoint_override_locks_only_its_own_billing_control() {
        let ns: api::Namespace = serde_json::from_value(json!({
            "ns": API_NS, "value": {"searchBaseURL": "https://example.invalid"},
            "revision": 0, "secrets": []
        }))
        .unwrap();
        assert!(Field::SearchBilling.billing_locked(&ns));
        assert!(!Field::FetchBilling.billing_locked(&ns));
    }

    #[test]
    fn refresh_withdraws_a_removed_provider_from_the_saved_draft() {
        let snapshot = |revision| {
            serde_json::from_value(json!({
            "writable": true, "namespaces": [{"ns": SELECTION_NS, "value": {}, "revision": revision, "secrets": []}]
        })).unwrap()
        };
        let mut panel = Panel {
            scope: Scope::Web,
            initially_open: Some(SELECTION_NS.into()),
            web: Some(Directory {
                search: vec![crate::dsh::settings::web::Provider {
                    id: "sample".into(),
                    title: None,
                }],
                fetch: vec![],
            }),
            ..Default::default()
        };
        panel.load(snapshot(3), Vec::new());
        panel.begin(false);
        panel.edit(KeyCode::Down.into());
        assert!(panel.save().is_some());
        panel.web.as_mut().unwrap().search.clear();
        panel.load(snapshot(4), Vec::new());
        assert!(panel.save().is_none());
    }
}
