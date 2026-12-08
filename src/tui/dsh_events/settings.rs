use super::*;
use crate::dsh::{client::DshApiError, presets::Preset, settings as api};

mod credentials;
mod panel;
mod providers;
mod web;

#[derive(Default)]
pub(super) struct Panel {
    snapshot: Option<api::Snapshot>,
    presets: Vec<Preset>,
    providers: api::providers::Catalog,
    credential: Option<credentials::Edit>,
    scope: Scope,
    web: Option<api::web::Directory>,
    namespace: Option<String>,
    initially_open: Option<String>,
    selected: usize,
    hit_rows: Option<(Rect, usize)>,
    draft: Option<Draft>,
    provider: Option<providers::Form>,
    candidates: Option<providers::Candidates>,
    after_provider_reload: Option<&'static str>,
    pending: bool,
    reload_required: bool,
    generation: u64,
    notice: Option<&'static str>,
}

#[derive(Default, PartialEq, Eq, Clone, Copy)]
pub(super) enum Scope {
    #[default]
    All,
    Models,
    Web,
}

struct Draft {
    path: Vec<String>,
    change: Change,
    model_list_base: Option<Value>,
}

enum Change {
    Scalar(Box<InputBuffer>),
    Preset(String),
    WebChoice(Option<String>),
    Reset,
}

impl Panel {
    fn section(&self) -> Option<&api::Namespace> {
        let ns = self.namespace.as_ref()?;
        self.snapshot
            .as_ref()?
            .namespaces
            .iter()
            .find(|row| &row.ns == ns)
    }

    fn editable(&self) -> bool {
        !self.pending
            && !self.reload_required
            && self.snapshot.as_ref().is_some_and(|view| view.writable)
    }

    fn load(&mut self, mut snapshot: api::Snapshot, presets: Vec<Preset>) {
        snapshot.namespaces.retain(|ns| match self.scope {
            Scope::All => true,
            Scope::Models => {
                ns.ns == api::providers::create::NAMESPACE
                    || self.providers.sections().any(|section| section == ns.ns)
            }
            Scope::Web => web::web_namespace(&ns.ns),
        });
        snapshot.namespaces.sort_by(|a, b| a.ns.cmp(&b.ns));
        if let Some(ns) = self.initially_open.take() {
            if snapshot.namespaces.iter().any(|row| row.ns == ns) {
                self.namespace = Some(ns);
            } else {
                self.notice = Some("tui.dsh_settings_namespace_missing");
            }
        }
        self.snapshot = Some(snapshot);
        self.presets = presets
            .into_iter()
            .filter(|preset| preset.broken.is_none())
            .collect();
        if self.namespace.is_some() && self.section().is_none() {
            self.notice = Some("tui.dsh_settings_namespace_missing");
            self.namespace = None;
            self.draft = None;
        }
        self.selected = self.selected.min(self.row_count().saturating_sub(1));
        self.reload_required = false;
    }

    fn row_count(&self) -> usize {
        if let Some(section) = self.section() {
            self.providers.rows(section).len() + self.fields(section).len()
        } else {
            self.snapshot
                .as_ref()
                .map_or(0, |view| view.namespaces.len())
        }
    }

    fn begin(&mut self, reset: bool) {
        self.notice = None;
        if self.namespace.is_none() && !reset {
            self.namespace = self
                .snapshot
                .as_ref()
                .and_then(|view| view.namespaces.get(self.selected))
                .map(|section| section.ns.clone());
            self.selected = 0;
            return;
        }
        if !self.editable() {
            return;
        }
        let Some(section) = self.section() else {
            return;
        };
        let credentials = self.providers.rows(section);
        if let Some(credential) = credentials.get(self.selected) {
            self.credential = credentials::Edit::begin(credential, reset);
            return;
        }
        let Some(field) = self
            .fields(section)
            .into_iter()
            .nth(self.selected - credentials.len())
        else {
            return;
        };
        self.begin_field(field, reset);
    }

    fn begin_field(&mut self, field: api::Field, reset: bool) {
        let Some(section) = self.section() else {
            return;
        };
        let model_list = field.secret.is_none()
            && field.value.is_array()
            && self.providers.is_model_list(&section.ns, &field.path);
        let preset_field =
            section.ns == api::PRESET_NAMESPACE && field.path == [api::DEFAULT_PRESET];
        let web_field = self.web_control(section, &field);
        if web_field.is_some_and(|control| control.billing_locked(section)) {
            self.notice = Some("tui.dsh_web_billing_locked");
            return;
        }
        let choices = web_field.and_then(|control| self.web_choices(control));
        if !reset && web_field.is_some_and(api::web::Field::is_provider) && choices.is_none() {
            self.notice = Some("tui.dsh_web_directory_failed");
            return;
        }
        if field.secret.is_some()
            || (!is_scalar(&field.value)
                && !model_list
                && !reset
                && !preset_field
                && choices.is_none())
        {
            return;
        }
        let change = if reset && field.overridden {
            Change::Reset
        } else if reset {
            return;
        } else if let Some(choices) = choices {
            let selected = field
                .value
                .as_str()
                .and_then(|id| choices.iter().find(|choice| choice.as_deref() == Some(id)))
                .cloned()
                .unwrap_or_else(|| choices[0].clone());
            Change::WebChoice(selected)
        } else if preset_field {
            let Some(preset) = self
                .presets
                .iter()
                .find(|p| field.value.as_str() == Some(&p.id))
                .or_else(|| self.presets.first())
            else {
                return;
            };
            Change::Preset(preset.id.clone())
        } else {
            let mut buffer = InputBuffer::new(Vec::new());
            buffer.insert_str(&scalar_text(&field.value));
            Change::Scalar(Box::new(buffer))
        };
        self.draft = Some(Draft {
            path: field.path,
            change,
            model_list_base: model_list.then_some(field.value),
        });
    }

    fn save(&mut self) -> Option<api::Action> {
        if !self.editable() {
            return None;
        }
        let draft = self.draft.as_ref()?;
        let section = self.section()?;
        let field = self
            .fields(section)
            .into_iter()
            .find(|f| f.path == draft.path && f.secret.is_none());
        let Some(field) = field else {
            self.notice = Some("tui.dsh_settings_field_missing");
            return None;
        };
        if let Some(original) = &draft.model_list_base
            && (original != &field.value || !self.providers.is_model_list(&section.ns, &field.path))
        {
            self.notice = Some("tui.dsh_model_list_stale");
            return None;
        }
        let web_field = self.web_control(section, &field);
        if web_field.is_some_and(|control| control.billing_locked(section)) {
            self.notice = Some("tui.dsh_web_billing_locked");
            return None;
        }
        let operation = match &draft.change {
            Change::Reset if field.overridden => api::Operation::Unset,
            Change::Preset(id) if self.presets.iter().any(|preset| &preset.id == id) => {
                api::Operation::Set(Value::String(id.clone()))
            }
            Change::WebChoice(id) => {
                let field_type = web_field?;
                if !self
                    .web_choices(field_type)
                    .is_some_and(|choices| choices.contains(id))
                {
                    self.notice = Some("tui.dsh_settings_field_missing");
                    return None;
                }
                web::billing_operation(field_type, id.clone(), &field.base)
            }
            Change::Scalar(buffer) if draft.model_list_base.is_some() => {
                let Some(value) = parse_model_list(buffer.text()) else {
                    self.notice = Some("tui.dsh_model_list_json");
                    return None;
                };
                api::Operation::Set(value)
            }
            Change::Scalar(buffer)
                if web_field == Some(api::web::Field::BaseUrl)
                    && buffer.text().trim().is_empty() =>
            {
                api::Operation::Unset
            }
            Change::Scalar(buffer) => {
                let Some(value) = parse_scalar(buffer.text(), &field.value) else {
                    self.notice = Some("tui.dsh_settings_invalid_value");
                    return None;
                };
                api::Operation::Set(value)
            }
            _ => {
                self.notice = Some("tui.dsh_settings_field_missing");
                return None;
            }
        };
        Some(api::Action::Edit {
            ns: section.ns.clone(),
            revision: section.revision,
            path: draft.path.clone(),
            operation,
        })
    }

    fn move_row(&mut self, delta: isize) {
        self.selected = self
            .selected
            .saturating_add_signed(delta)
            .min(self.row_count().saturating_sub(1));
    }

    fn edit(&mut self, key: KeyEvent) -> Option<api::Action> {
        if matches!(key.code, KeyCode::Up | KeyCode::Down)
            && self
                .draft
                .as_ref()
                .is_some_and(|draft| matches!(draft.change, Change::WebChoice(_)))
        {
            self.move_web_choice(key.code == KeyCode::Down);
            return None;
        }
        let draft = self.draft.as_mut()?;
        if key.code == KeyCode::Esc {
            self.draft = None;
            return None;
        }
        if key.code == KeyCode::Enter {
            return self.save();
        }
        match &mut draft.change {
            Change::Scalar(buffer) => {
                if !super::super::keys::apply_buffer_edit_key(buffer, key)
                    && let KeyCode::Char(ch) = key.code
                    && !key
                        .modifiers
                        .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
                {
                    buffer.insert_str(ch.encode_utf8(&mut [0; 4]));
                }
            }
            Change::Preset(id) if matches!(key.code, KeyCode::Up | KeyCode::Down) => {
                if let Some(index) = self.presets.iter().position(|p| &p.id == id) {
                    let next = if key.code == KeyCode::Up {
                        index.saturating_sub(1)
                    } else {
                        index + 1
                    };
                    if let Some(preset) = self.presets.get(next) {
                        id.clone_from(&preset.id);
                    }
                }
            }
            _ => {}
        }
        None
    }
}

fn is_scalar(value: &Value) -> bool {
    value.is_string() || value.is_boolean() || value.is_number()
}

fn scalar_text(value: &Value) -> String {
    value
        .as_str()
        .map_or_else(|| value.to_string(), str::to_owned)
}

fn parse_scalar(text: &str, current: &Value) -> Option<Value> {
    if current.is_string() {
        return Some(Value::String(text.to_owned()));
    }
    let value: Value = serde_json::from_str(text).ok()?;
    ((current.is_boolean() && value.is_boolean()) || (current.is_number() && value.is_number()))
        .then_some(value)
}

fn parse_model_list(text: &str) -> Option<Value> {
    let value: Value = serde_json::from_str(text).ok()?;
    let mut ids = std::collections::HashSet::new();
    for model in value.as_array()? {
        let id = model.get("id")?.as_str()?;
        if id.is_empty() || id.trim() != id || !ids.insert(id) {
            return None;
        }
    }
    Some(value)
}

impl DshState {
    fn request_settings(&mut self, action: api::Action) {
        let Some(panel) = self.settings.as_mut() else {
            return;
        };
        self.settings_request = self.settings_request.wrapping_add(1);
        let request = self.settings_request;
        let generation = self.generation;
        panel.pending = true;
        panel.generation = generation;
        panel.notice = None;
        let client = self.client.clone();
        let events = self.events.clone();
        std::thread::spawn(move || {
            let result = action.execute(&client);
            let _ = events.send(DshEvent::Reply(TaskReply::Settings {
                generation,
                request,
                result,
            }));
        });
    }
}

impl App {
    pub(super) fn open_dsh_settings(&mut self, ns: &str, scope: Scope) {
        let Some(dsh) = self.dsh.as_mut().filter(|dsh| dsh.connected) else {
            self.flash_message(UiMessage::new("tui.dsh_connecting"));
            return;
        };
        dsh.settings = Some(Panel {
            initially_open: (!ns.is_empty()).then(|| ns.to_owned()),
            scope,
            ..Panel::default()
        });
        dsh.request_settings(api::Action::Load {
            web_only: scope == Scope::Web,
        });
    }

    pub(in crate::tui) fn dsh_settings_open(&self) -> bool {
        self.dsh.as_ref().is_some_and(|dsh| dsh.settings.is_some())
    }

    pub(super) fn dsh_settings_reply(
        &mut self,
        generation: u64,
        request: u64,
        result: Result<api::Reply, DshApiError>,
    ) {
        let Some(panel) = self
            .dsh
            .as_mut()
            .filter(|dsh| dsh.generation == generation && request == dsh.settings_request)
            .and_then(|dsh| dsh.settings.as_mut())
            .filter(|panel| panel.pending)
        else {
            return;
        };
        panel.pending = false;
        match result {
            Ok(api::Reply::Loaded {
                snapshot,
                presets,
                providers,
                web,
            }) => {
                panel.providers = providers;
                panel.web = web;
                panel.load(snapshot, presets);
                if let Some(notice) = panel.after_provider_reload.take() {
                    panel.notice = Some(notice);
                }
            }
            Ok(api::Reply::DiscoveredModels(models)) => panel.discovered(models),
            Ok(api::Reply::ProviderCreated { missing }) => {
                panel.provider = None;
                panel.namespace = Some(api::providers::create::NAMESPACE.into());
                panel.after_provider_reload = Some(if missing.is_some() {
                    "tui.dsh_provider_created_key_pending"
                } else {
                    "tui.dsh_provider_created"
                });
                if let Some(dsh) = &mut self.dsh {
                    dsh.request_settings(api::Action::Load { web_only: false });
                }
            }
            Ok(api::Reply::CredentialSaved(reference, status)) => {
                panel.providers.update_credential(reference, status);
                panel.notice = Some("tui.dsh_settings_saved");
            }
            Ok(api::Reply::Saved(section)) => {
                let Some(previous) = panel
                    .snapshot
                    .as_mut()
                    .and_then(|view| view.namespaces.iter_mut().find(|row| row.ns == section.ns))
                else {
                    return;
                };
                *previous = section;
                panel.draft = None;
                panel.selected = panel.selected.min(panel.row_count().saturating_sub(1));
                panel.notice = Some("tui.dsh_settings_saved");
            }
            Err(error) if error.code == "llm/model-discovery-rejected" => {
                panel.notice = Some("tui.dsh_model_discovery_failed");
            }
            Err(error) => {
                panel.reload_required = true;
                panel.notice = Some(match error.code.as_str() {
                    "settings/conflict" => "tui.dsh_settings_conflict",
                    "settings/rejected" | "credential/rejected" => "tui.dsh_settings_rejected",
                    _ => "tui.dsh_settings_failed",
                });
            }
        }
    }

    pub(in crate::tui) fn dsh_settings_key(&mut self, key: KeyEvent) -> bool {
        let Some(dsh) = self.dsh.as_mut() else {
            return false;
        };
        let Some(panel) = dsh.settings.as_mut() else {
            return false;
        };
        if panel.generation != dsh.generation || !dsh.connected {
            panel.pending = false;
            panel.reload_required = true;
            panel.notice = Some("tui.dsh_settings_failed");
            panel.credential = None;
            panel.provider = None;
            panel.candidates = None;
        }
        if panel.pending {
            return true;
        }
        if key.code == KeyCode::Char('r') && key.modifiers == KeyModifiers::CONTROL {
            panel.credential = None;
            panel.provider = None;
            panel.candidates = None;
            if dsh.connected {
                let web_only = panel.scope == Scope::Web;
                dsh.request_settings(api::Action::Load { web_only });
            }
            return true;
        }
        if panel.candidates.is_some() {
            panel.candidate_key(key);
            return true;
        }
        if panel.provider.is_some() {
            if let Some(action) = panel.provider_key(key) {
                dsh.request_settings(action);
            }
            return true;
        }
        if key.code == KeyCode::F(3)
            && panel.editable()
            && let Some(action) = panel.discover_existing()
        {
            dsh.request_settings(action);
            return true;
        }
        if panel.credential.is_some() {
            if let Some(action) = panel.credential_key(key) {
                dsh.request_settings(action);
            }
            return true;
        }
        if panel.draft.is_some() {
            if let Some(action) = panel.edit(key) {
                dsh.request_settings(action);
            }
            return true;
        }
        match key.code {
            KeyCode::Esc if panel.namespace.is_some() => {
                panel.namespace = None;
                panel.selected = 0;
                panel.notice = None;
            }
            KeyCode::Esc => dsh.settings = None,
            KeyCode::Enter => panel.begin(false),
            KeyCode::Char('a' | 'A') => panel.begin_provider(),
            KeyCode::Char('d') => panel.begin(true),
            KeyCode::Up => panel.move_row(-1),
            KeyCode::Down => panel.move_row(1),
            KeyCode::PageUp => panel.move_row(-10),
            KeyCode::PageDown => panel.move_row(10),
            _ => {}
        }
        true
    }

    pub(in crate::tui) fn paste_dsh_settings(&mut self, text: &str) {
        let Some(panel) = self
            .dsh
            .as_mut()
            .and_then(|dsh| dsh.settings.as_mut())
            .filter(|panel| !panel.pending)
        else {
            return;
        };
        if panel.candidates.is_some() {
            return;
        }
        if let Some(form) = &mut panel.provider {
            form.insert(text.trim_matches(['\r', '\n']));
        } else if let Some(edit) = &mut panel.credential {
            edit.insert(text.trim_matches(['\r', '\n']));
        } else if let Some(Draft {
            change: Change::Scalar(buffer),
            ..
        }) = &mut panel.draft
        {
            buffer.insert_str(text);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn existing_provider_discovery_sends_endpoint_without_credential_value() {
        let provider = "custom.route";
        let mut panel = Panel {
            scope: Scope::Models,
            initially_open: Some("llm-pi-ai".into()),
            providers: api::providers::Catalog::test_directory(json!([{
                "provider": provider, "displayName": "Fixture",
                "settingsNs": "llm-pi-ai", "settingsPath": ["providers", provider]
            }])),
            ..Panel::default()
        };
        let snapshot = serde_json::from_value(json!({
            "writable": true,
            "namespaces": [{
                "ns":"llm-pi-ai", "revision":8, "secrets":[],
                "value":{"providers":{provider:{
                    "api":"openai-completions", "baseURL":"https://example.test/v1",
                    "apiKeyEnv":"FIXTURE_API_KEY", "models":[{"id":"old"}]
                }}}
            }]
        }))
        .unwrap();
        panel.load(snapshot, Vec::new());
        panel.draft = Some(Draft {
            path: ["providers", provider, "models"]
                .map(str::to_owned)
                .to_vec(),
            change: Change::Scalar(Box::default()),
            model_list_base: Some(json!([{"id":"old"}])),
        });
        let Some(api::Action::DiscoverModels { namespace, request }) = panel.discover_existing()
        else {
            panic!("expected a host discovery request");
        };
        assert_eq!(namespace, "llm-pi-ai");
        assert_eq!(
            request,
            json!({
                "provider":provider, "baseURL":"https://example.test/v1", "api":"openai-completions"
            })
        );
    }

    #[test]
    fn configured_provider_model_list_saves_only_its_native_path() {
        let provider = "custom.route";
        let mut panel = Panel {
            scope: Scope::Models,
            initially_open: Some("llm-pi-ai".into()),
            providers: api::providers::Catalog::test_directory(json!([{
                "provider": provider, "displayName": "Fixture",
                "settingsNs": "llm-pi-ai", "settingsPath": ["providers", provider]
            }])),
            ..Panel::default()
        };
        let snapshot = |name: &str, revision| {
            serde_json::from_value(json!({
            "writable": true,
            "namespaces": [{
                "ns": "llm-pi-ai", "revision": revision, "secrets": [],
                "value": {"providers": {provider: {
                    "models": [{"id": "fixture-model", "name": name, "input": ["text", "image"]}]
                }}}
            }]
        })).unwrap()
        };
        panel.load(snapshot("Before", 8), Vec::new());
        panel.begin(false);
        let Some(Draft {
            change: Change::Scalar(buffer),
            ..
        }) = &mut panel.draft
        else {
            panic!("the configured models row must open for editing");
        };
        buffer.clear();
        buffer.insert_str(r#"[{"id":"fixture-model","name":"After","input":["text","image"]}]"#);
        let Some(api::Action::Edit {
            ns,
            revision,
            path,
            operation: api::Operation::Set(value),
        }) = panel.save()
        else {
            panic!("valid model settings must produce a Host edit")
        };
        assert_eq!(ns, "llm-pi-ai");
        assert_eq!(revision, 8);
        assert_eq!(path, ["providers", provider, "models"]);
        assert_eq!(
            value,
            json!([{"id":"fixture-model","name":"After","input":["text","image"]}])
        );
        panel.load(snapshot("Changed elsewhere", 9), Vec::new());
        assert!(
            panel.save().is_none(),
            "another client's list must remain intact after reload"
        );
    }

    #[test]
    fn stale_settings_draft_requires_a_fresh_revision_and_another_confirmation() {
        let snapshot = |revision, on| {
            serde_json::from_value(json!({
            "writable": true,
            "namespaces": [{"ns": "web", "value": {"on": on}, "revision": revision, "secrets": []}],
        })).unwrap()
        };
        let mut panel = Panel {
            initially_open: Some("web".into()),
            ..Panel::default()
        };
        panel.load(snapshot(2, false), Vec::new());
        panel.begin(false);
        panel.reload_required = true;
        assert!(panel.save().is_none());
        assert!(panel.draft.is_some());
        panel.load(snapshot(3, true), Vec::new());
        assert!(matches!(
            panel.save(),
            Some(api::Action::Edit {
                revision: 3,
                operation: api::Operation::Set(Value::Bool(false)),
                ..
            })
        ));
    }
}
