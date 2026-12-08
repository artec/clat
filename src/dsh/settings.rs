use super::client::{DshApiError, DshClient};
use serde::Deserialize;
use serde_json::{Value, json};

pub(crate) mod providers;
pub(crate) mod web;

pub(crate) const PRESET_NAMESPACE: &str = "agent-preset-registry";
pub(crate) const DEFAULT_PRESET: &str = "selectedDefault";

#[derive(Debug, Deserialize)]
pub(crate) struct Snapshot {
    pub(crate) writable: bool,
    pub(crate) namespaces: Vec<Namespace>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct Namespace {
    pub(crate) ns: String,
    pub(crate) value: Value,
    #[serde(default)]
    pub(crate) schema: Value,
    #[serde(default)]
    pub(crate) base: Value,
    #[serde(default)]
    pub(crate) user: Value,
    pub(crate) revision: u64,
    secrets: Vec<Secret>,
}

#[derive(Debug, Deserialize)]
struct Secret {
    path: Vec<String>,
    set: bool,
}

#[derive(Debug)]
pub(crate) struct Field {
    pub(crate) path: Vec<String>,
    pub(crate) value: Value,
    pub(crate) base: Value,
    pub(crate) overridden: bool,
    pub(crate) secret: Option<bool>,
}

impl Namespace {
    pub(crate) fn fields(&self) -> Vec<Field> {
        let mut fields = Vec::new();
        self.collect_fields(&self.value, &mut Vec::new(), &mut fields);
        if self.ns == PRESET_NAMESPACE && !fields.iter().any(|f| f.path == [DEFAULT_PRESET]) {
            let path = vec![DEFAULT_PRESET.to_owned()];
            let mut field = self.field(&path, self.value["default"].clone());
            field.base = self.value["default"].clone();
            fields.push(field);
        }
        if self.ns == PRESET_NAMESPACE {
            fields.retain(|field| field.path != ["default"]);
            if let Some(field) = fields
                .iter_mut()
                .find(|field| field.path == [DEFAULT_PRESET])
                && field.base.is_null()
            {
                field.base = self.value["default"].clone();
            }
        }
        let optional: &[(&str, Value)] = match self.ns.as_str() {
            web::SELECTION_NS => &[
                ("searchProvider", Value::Null),
                ("fetchProvider", Value::Null),
            ],
            web::LEGACY_NS => &[("baseURL", Value::String(String::new()))],
            _ => &[],
        };
        for (key, default) in optional {
            let path = [(*key).to_owned()];
            if !fields.iter().any(|field| field.path == path)
                && !self
                    .secrets
                    .iter()
                    .any(|secret| path.starts_with(&secret.path))
            {
                fields.push(self.field(&path, default.clone()));
            }
        }
        fields.extend(self.secrets.iter().map(|secret| Field {
            secret: Some(secret.set),
            ..self.field(&secret.path, Value::Null)
        }));
        fields
    }

    fn collect_fields(&self, value: &Value, path: &mut Vec<String>, fields: &mut Vec<Field>) {
        if self
            .secrets
            .iter()
            .any(|secret| path.starts_with(&secret.path))
        {
            return;
        }
        if let Some(object) = value.as_object() {
            for (key, value) in object {
                path.push(key.clone());
                self.collect_fields(value, path, fields);
                path.pop();
            }
        } else if !path.is_empty() && !self.secrets.iter().any(|s| s.path.starts_with(path)) {
            fields.push(self.field(path, value.clone()));
        }
    }

    fn field(&self, path: &[String], value: Value) -> Field {
        Field {
            path: path.to_vec(),
            value,
            base: Self::locate(&self.base, path)
                .cloned()
                .unwrap_or(Value::Null),
            overridden: Self::locate(&self.user, path).is_some(),
            secret: None,
        }
    }

    fn locate<'a>(value: &'a Value, path: &[String]) -> Option<&'a Value> {
        path.iter().try_fold(value, |node, key| node.get(key))
    }
}

pub(crate) fn describe(client: &DshClient) -> Result<Snapshot, DshApiError> {
    decode(client.call("settings/describe", json!({}))?)
}

pub(crate) enum Operation {
    Set(Value),
    Unset,
}

pub(crate) enum Action {
    Load {
        web_only: bool,
    },
    CreateProvider(providers::create::NewProvider),
    DiscoverModels {
        namespace: String,
        request: Value,
    },
    WriteCredential {
        reference: String,
        value: Option<String>,
    },
    Edit {
        ns: String,
        revision: u64,
        path: Vec<String>,
        operation: Operation,
    },
}

#[derive(Debug)]
pub(crate) enum Reply {
    Loaded {
        snapshot: Snapshot,
        presets: Vec<super::presets::Preset>,
        providers: providers::Catalog,
        web: Option<web::Directory>,
    },
    Saved(Namespace),
    ProviderCreated {
        missing: Option<String>,
    },
    DiscoveredModels(Vec<providers::create::DiscoverModel>),
    CredentialSaved(String, providers::Credential),
}

impl Action {
    pub(crate) fn execute(self, client: &DshClient) -> Result<Reply, DshApiError> {
        match self {
            Self::Load { web_only } => {
                let snapshot = describe(client)?;
                let presets = if !web_only
                    && snapshot
                        .namespaces
                        .iter()
                        .any(|ns| ns.ns == PRESET_NAMESPACE)
                {
                    super::presets::list(client).unwrap_or_default()
                } else {
                    Vec::new()
                };
                let web = snapshot
                    .namespaces
                    .iter()
                    .any(|ns| ns.ns == web::SELECTION_NS)
                    .then(|| web::Directory::read(client).ok())
                    .flatten();
                let mut providers = if web_only {
                    providers::Catalog::default()
                } else {
                    providers::Catalog::read(client, &snapshot).unwrap_or_else(|_| {
                        providers::Catalog {
                            incomplete: true,
                            ..Default::default()
                        }
                    })
                };
                if let Some(web) = &web {
                    providers.read_legacy_web_key(client, &snapshot, web);
                }
                Ok(Reply::Loaded {
                    snapshot,
                    presets,
                    providers,
                    web,
                })
            }
            Self::CreateProvider(draft) => draft.apply(client),
            Self::DiscoverModels { namespace, request } => {
                providers::create::discover(client, namespace, request).map(Reply::DiscoveredModels)
            }
            Self::WriteCredential { reference, value } => {
                providers::write_credential(client, &reference, value)
                    .map(|status| Reply::CredentialSaved(reference, status))
            }
            Self::Edit {
                ns,
                revision,
                path,
                operation,
            } => {
                web::check_provider(client, &ns, &path, &operation)?;
                mutate(client, &ns, revision, &path, operation).map(Reply::Saved)
            }
        }
    }
}

pub(crate) fn mutate(
    client: &DshClient,
    ns: &str,
    revision: u64,
    path: &[String],
    operation: Operation,
) -> Result<Namespace, DshApiError> {
    mutate_fields(client, ns, revision, [(path.to_vec(), operation)])
}

pub(crate) fn mutate_fields(
    client: &DshClient,
    ns: &str,
    revision: u64,
    edits: impl IntoIterator<Item = (Vec<String>, Operation)>,
) -> Result<Namespace, DshApiError> {
    let ops = edits
        .into_iter()
        .map(|(path, operation)| match operation {
            Operation::Set(value) => json!({"op": "set", "path": path, "value": value}),
            Operation::Unset => json!({"op": "unset", "path": path}),
        })
        .collect::<Vec<_>>();
    decode(client.call(
        "settings/mutate",
        json!({"ns": ns, "ops": ops, "expectedRevision": revision}),
    )?)
}

fn decode<T: serde::de::DeserializeOwned>(value: Value) -> Result<T, DshApiError> {
    serde_json::from_value(value).map_err(|_| DshApiError {
        code: "protocol".into(),
        message: "invalid settings reply".into(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_fields_hide_secret_values_and_keep_paths_lossless() {
        let namespace: Namespace = decode(json!({
            "ns": "example",
            "value": {"provider.with.dot": {"key": "secret", "on": true}},
            "base": {"provider.with.dot": {"on": false}},
            "user": {"provider.with.dot": {"on": true}},
            "secrets": [{"path": ["provider.with.dot", "key"], "set": true}],
            "revision": 5,
        }))
        .unwrap();
        let fields = namespace.fields();
        assert_eq!(fields[0].path, ["provider.with.dot", "on"]);
        assert!(fields[0].overridden);
        assert_eq!(fields[0].base, false);
        assert_eq!(fields[1].secret, Some(true));
        assert!(fields[1].value.is_null());
    }
}
