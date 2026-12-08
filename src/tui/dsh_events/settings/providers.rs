use super::*;
use crate::dsh::settings::providers::create::{self, DiscoverModel, Endpoint, NewProvider};
use crate::tui::popup::truncate_display_width;
use ratatui::text::Line;

pub(super) struct Form {
    revision: u64,
    protocols: Vec<String>,
    protocol: usize,
    field: usize,
    route: InputBuffer,
    title: InputBuffer,
    address: InputBuffer,
    models: InputBuffer,
    key: String,
    review: bool,
}

impl Form {
    fn endpoint(&self) -> Endpoint {
        Endpoint {
            base_url: self.address.text().trim().to_owned(),
            protocol: self.protocols[self.protocol].clone(),
        }
    }

    fn provider(&self) -> Option<NewProvider> {
        let Value::Array(models) = parse_model_list(self.models.text())? else {
            return None;
        };
        let provider = NewProvider {
            revision: self.revision,
            route: self.route.text().trim().into(),
            name: self.title.text().trim().into(),
            endpoint: self.endpoint(),
            models,
            key: self.key.trim().into(),
        };
        provider.valid().then_some(provider)
    }

    fn buffer(&mut self) -> Option<&mut InputBuffer> {
        match self.field {
            0 => Some(&mut self.route),
            1 => Some(&mut self.title),
            2 => Some(&mut self.address),
            4 => Some(&mut self.models),
            _ => None,
        }
    }

    pub(super) fn insert(&mut self, text: &str) {
        if self.review || text.chars().any(char::is_control) {
            return;
        }
        if self.field == 5 {
            self.key.push_str(text);
        } else if let Some(buffer) = self.buffer() {
            buffer.insert_str(text);
        }
    }

    fn edit(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Tab => self.field = (self.field + 1) % 6,
            KeyCode::BackTab => self.field = (self.field + 5) % 6,
            KeyCode::Left | KeyCode::Right if self.field == 3 => {
                let length = self.protocols.len();
                let step = if key.code == KeyCode::Right {
                    1
                } else {
                    length - 1
                };
                self.protocol = (self.protocol + step) % length;
            }
            KeyCode::Backspace if self.field == 5 => {
                self.key.pop();
            }
            _ => {
                if self.buffer().is_some_and(|buffer| {
                    super::super::super::keys::apply_buffer_edit_key(buffer, key)
                }) {
                    return;
                }
                if let KeyCode::Char(ch) = key.code
                    && !key
                        .modifiers
                        .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
                {
                    self.insert(ch.encode_utf8(&mut [0; 4]));
                }
            }
        }
    }

    pub(super) fn rows(&self, locale: LocaleContext, width: usize) -> Vec<Line<'static>> {
        let values = [
            ("tui.dsh_provider_route", self.route.text()),
            ("tui.dsh_provider_name", self.title.text()),
            ("mcp_settings.url", self.address.text()),
            (
                "tui.dsh_provider_protocol",
                self.protocols[self.protocol].as_str(),
            ),
            ("tui.dsh_provider_models", self.models.text()),
            (
                "tui.dsh_mcp_credential_secret",
                if self.key.is_empty() {
                    ""
                } else {
                    "••••••"
                },
            ),
        ];
        values
            .into_iter()
            .enumerate()
            .map(|(index, (label, value))| {
                let cursor = if index == self.field && !self.review {
                    "› "
                } else {
                    "  "
                };
                Line::raw(truncate_display_width(
                    &format!("{cursor}{}  {value}", locale.text(label)),
                    width,
                ))
            })
            .collect()
    }

    pub(super) fn key_hint(&self) -> &'static str {
        if self.review {
            "tui.dsh_provider_confirm"
        } else {
            "tui.dsh_provider_form_keys"
        }
    }
}

pub(super) struct Candidates {
    models: Vec<DiscoverModel>,
    pub(super) selected: usize,
}

impl Candidates {
    pub(super) fn rows(&self, width: usize) -> Vec<Line<'static>> {
        self.models
            .iter()
            .enumerate()
            .map(|(index, model)| {
                let detail = model
                    .name
                    .as_ref()
                    .filter(|name| *name != &model.id)
                    .map_or_else(
                        || model.id.clone(),
                        |name| format!("{}  ·  {name}", model.id),
                    );
                crate::tui::popup::selectable_row(
                    &truncate_display_width(&detail, width.saturating_sub(2)),
                    "",
                    index == self.selected,
                )
            })
            .collect()
    }
}

impl Panel {
    pub(super) fn begin_provider(&mut self) {
        if self.scope != Scope::Models || !self.editable() {
            return;
        }
        let Some(section) = self.snapshot.as_ref().and_then(|snapshot| {
            snapshot
                .namespaces
                .iter()
                .find(|ns| ns.ns == create::NAMESPACE)
        }) else {
            return;
        };
        let protocols = create::protocols(section);
        if protocols.is_empty() {
            return;
        }
        self.provider = Some(Form {
            revision: section.revision,
            protocols,
            protocol: 0,
            field: 0,
            route: InputBuffer::default(),
            title: InputBuffer::default(),
            address: InputBuffer::default(),
            models: InputBuffer::default(),
            key: String::new(),
            review: false,
        });
        self.notice = None;
    }

    pub(super) fn provider_key(&mut self, key: KeyEvent) -> Option<api::Action> {
        let editable = self.editable();
        let form = self.provider.as_mut()?;
        self.notice = None;
        match key.code {
            KeyCode::Esc if form.review => form.review = false,
            KeyCode::Esc => self.provider = None,
            KeyCode::F(3) if editable && !form.review => {
                let endpoint = form.endpoint();
                if endpoint.valid() {
                    let mut request =
                        serde_json::json!({"baseURL": endpoint.base_url, "api": endpoint.protocol});
                    if !form.key.trim().is_empty() {
                        request["apiKey"] = serde_json::json!(form.key.trim());
                    }
                    return Some(api::Action::DiscoverModels {
                        namespace: create::NAMESPACE.into(),
                        request,
                    });
                }
                self.notice = Some("tui.dsh_provider_invalid_endpoint");
            }
            KeyCode::Enter if editable => {
                if let Some(provider) = form.provider() {
                    if form.review {
                        form.review = false;
                        return Some(api::Action::CreateProvider(provider));
                    }
                    form.review = true;
                } else {
                    self.notice = Some("tui.dsh_provider_invalid");
                }
            }
            _ if !form.review => form.edit(key),
            _ => {}
        }
        None
    }

    pub(super) fn discover_existing(&self) -> Option<api::Action> {
        let section = self.section()?;
        let draft = self
            .draft
            .as_ref()
            .filter(|draft| draft.model_list_base.is_some())?;
        let (_, path) = draft.path.split_last()?;
        let provider = self.providers.discovery_route(&section.ns, path)?;
        let mut request = serde_json::json!({"provider": provider});
        if let Some(profile) = path
            .iter()
            .try_fold(&section.value, |value, part| value.get(part))
        {
            for key in ["baseURL", "api"] {
                if let Some(value) = profile[key].as_str().filter(|value| !value.is_empty()) {
                    request[key] = serde_json::json!(value);
                }
            }
        }
        Some(api::Action::DiscoverModels {
            namespace: section.ns.clone(),
            request,
        })
    }

    pub(super) fn discovered(&mut self, models: Vec<DiscoverModel>) {
        if models.is_empty() {
            self.notice = Some("tui.dsh_model_discovery_empty");
        } else {
            self.candidates = Some(Candidates {
                models,
                selected: 0,
            });
        }
    }

    pub(super) fn candidate_key(&mut self, key: KeyEvent) {
        let Some(view) = &mut self.candidates else {
            return;
        };
        match key.code {
            KeyCode::Esc => self.candidates = None,
            KeyCode::Up => view.selected = view.selected.saturating_sub(1),
            KeyCode::Down => view.selected = (view.selected + 1).min(view.models.len() - 1),
            KeyCode::Enter => {
                let model = &view.models[view.selected];
                let buffer = if let Some(form) = &mut self.provider {
                    Some(&mut form.models)
                } else if let Some(Draft {
                    change: Change::Scalar(buffer),
                    ..
                }) = &mut self.draft
                {
                    Some(buffer.as_mut())
                } else {
                    None
                };
                if let Some(buffer) = buffer {
                    if add_candidate(buffer, model) {
                        self.notice = Some("tui.dsh_model_discovery_added");
                    } else {
                        self.notice = Some("tui.dsh_provider_invalid");
                    }
                }
            }
            _ => {}
        }
    }
}

fn add_candidate(buffer: &mut InputBuffer, model: &DiscoverModel) -> bool {
    let mut models = if buffer.text().trim().is_empty() {
        Vec::new()
    } else {
        let Some(Value::Array(models)) = parse_model_list(buffer.text()) else {
            return false;
        };
        models
    };
    if !models.iter().any(|candidate| candidate["id"] == model.id) {
        models.push(model.declaration());
        *buffer = InputBuffer::default();
        buffer.insert_str(&Value::Array(models).to_string());
    }
    true
}
