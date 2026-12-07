use std::collections::BTreeMap;

use serde::Deserialize;
use serde_json::{Value, json};

use super::client::{DshApiError, DshClient};

#[derive(Debug, Deserialize)]
#[serde(untagged)]
pub(crate) enum Text {
    Plain(String),
    Localized(BTreeMap<String, String>),
}

impl Text {
    pub(crate) fn resolve(&self, language: &str) -> Option<&str> {
        match self {
            Self::Plain(value) => Some(value),
            Self::Localized(values) => {
                let id = language.to_ascii_lowercase();
                values
                    .get(&id)
                    .or_else(|| id.split_once('-').and_then(|(root, _)| values.get(root)))
                    .or_else(|| values.get("en"))
                    .map(String::as_str)
            }
        }
    }
}

#[derive(Debug, Deserialize)]
pub(crate) struct Metadata {
    pub(crate) title: Option<Text>,
    pub(crate) description: Option<Text>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct InstallTarget {
    pub(crate) spec: String,
    pub(crate) version: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Bundle {
    pub(crate) name: String,
    pub(crate) version: Option<String>,
    pub(crate) meta: Option<Metadata>,
    pub(crate) description: Option<String>,
    pub(crate) enabled: bool,
    pub(crate) installed: bool,
    pub(crate) removable: bool,
    pub(crate) availability: String,
    pub(crate) install_target: Option<InstallTarget>,
    pub(crate) update: Option<String>,
    pub(crate) read_only_reason: Option<String>,
    pub(crate) error: Option<ManagementError>,
}

impl Bundle {
    pub(crate) fn usable(&self) -> bool {
        matches!(self.availability.as_str(), "installation" | "profile")
    }

    pub(crate) fn title(&self, language: &str) -> &str {
        self.meta
            .as_ref()
            .and_then(|meta| meta.title.as_ref())
            .and_then(|title| title.resolve(language))
            .unwrap_or(&self.name)
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Entry {
    pub(crate) entry_id: String,
    pub(crate) module_name: String,
    pub(crate) meta: Option<Metadata>,
    pub(crate) enabled: bool,
    pub(crate) fiber_phase: Option<String>,
    pub(crate) patch_id: Option<String>,
    pub(crate) read_only_reason: Option<String>,
}

impl Metadata {
    pub(crate) fn summary(&self, language: &str) -> Option<&str> {
        self.description.as_ref()?.resolve(language)
    }
}

impl Entry {
    pub(crate) fn writable(&self) -> bool {
        self.patch_id.is_some() && self.read_only_reason.is_none()
    }
    pub(crate) fn title(&self, language: &str) -> Option<&str> {
        self.meta.as_ref()?.title.as_ref()?.resolve(language)
    }
}

#[derive(Debug)]
pub(crate) struct Catalog {
    pub(crate) bundles: Vec<Bundle>,
    pub(crate) entries: Vec<Entry>,
}

impl Catalog {
    pub(crate) fn read(client: &DshClient) -> Result<Self, DshApiError> {
        Ok(Self {
            bundles: bundles(client)?,
            entries: entries(client)?,
        })
    }
}

fn bundles(client: &DshClient) -> Result<Vec<Bundle>, DshApiError> {
    decode(client.call("pluginManager/listBundles", json!({}))?)
}

fn entries(client: &DshClient) -> Result<Vec<Entry>, DshApiError> {
    decode(client.call("pluginManager/listPlugins", json!({}))?)
}

#[derive(Debug, Deserialize)]
pub(crate) struct ManagementError {
    pub(crate) code: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum Application {
    Applied,
    RestartRequired,
    Overridden,
    Failed,
    Cancelled,
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Change {
    pub(crate) application: Application,
    pub(crate) changed: bool,
    pub(crate) error: Option<ManagementError>,
    #[serde(default)]
    pub(crate) pending_builds: Vec<String>,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "status", rename_all = "lowercase")]
pub(crate) enum Inspection {
    Accepted {
        kind: String,
        name: Option<String>,
        version: Option<String>,
        description: Option<String>,
        bundle: Option<bool>,
        registry: Option<String>,
        host: Option<String>,
    },
    Refused {
        problem: String,
    },
}

#[derive(Debug)]
pub(crate) struct Reviewed {
    pub(crate) spec: String,
    pub(crate) name: Option<String>,
    pub(crate) version: Option<String>,
    pub(crate) via: Option<String>,
    pub(crate) kind: String,
    pub(crate) registry: Option<String>,
    pub(crate) description: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "status", rename_all = "lowercase")]
pub(crate) enum Versions {
    Listed {
        installed: String,
        registry: Option<String>,
        versions: Vec<Version>,
    },
    Refused {
        problem: String,
    },
}

#[derive(Debug, Deserialize)]
pub(crate) struct Version {
    pub(crate) version: String,
    pub(crate) bundle: bool,
    pub(crate) deprecated: Option<String>,
    pub(crate) incompatible: Option<Value>,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "status", rename_all = "lowercase")]
pub(crate) enum Document {
    Found { markdown: String },
    None,
}

#[derive(Debug, Deserialize)]
struct UpdateResult {
    result: Change,
    restore: Option<Change>,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "status", rename_all = "kebab-case")]
pub(crate) enum Cancellation {
    Cancelled,
    TooLate,
    NotRunning,
}

pub(crate) enum Action {
    Load,
    Details {
        name: String,
        language: String,
    },
    ToggleEntry {
        id: String,
        patch: String,
        enabled: bool,
    },
    ToggleBundle {
        name: String,
        version: Option<String>,
        enabled: bool,
    },
    Remove {
        name: String,
        version: Option<String>,
        installed: bool,
    },
    Inspect {
        spec: String,
        known: Option<(String, String)>,
    },
    Install {
        reviewed: Reviewed,
        request: String,
    },
    CancelInstall(String),
    Versions(String),
    Update {
        name: String,
        from: String,
        target: String,
        registry: Option<String>,
        request: String,
    },
}

#[derive(Debug)]
pub(crate) enum Reply {
    Loaded(Catalog),
    Details(String, Document),
    Reviewed(Reviewed),
    Versions(String, Versions),
    Changed(Change, Option<Change>, Result<Catalog, DshApiError>),
    Cancellation(Cancellation),
}

impl Action {
    pub(crate) fn execute(self, client: &DshClient) -> Result<Reply, DshApiError> {
        match self {
            Self::Load => Catalog::read(client).map(Reply::Loaded),
            Self::Details { name, language } => {
                let document = decode(client.call(
                    "pluginManager/readBundleDetail",
                    json!({"name": name, "language": language}),
                )?)?;
                Ok(Reply::Details(name, document))
            }
            Self::Inspect { spec, known } => inspect(client, spec, known).map(Reply::Reviewed),
            Self::CancelInstall(request) => decode(
                client
                    .with_timeout(std::time::Duration::from_secs(180))
                    .call("pluginManager/cancelInstall", json!({"requestId": request}))?,
            )
            .map(Reply::Cancellation),
            Self::Versions(name) => {
                let versions =
                    decode(client.call("pluginManager/listVersions", json!({"name": name}))?)?;
                Ok(Reply::Versions(name, versions))
            }
            action => {
                let (change, restore) = action.change(client)?;
                Ok(Reply::Changed(change, restore, Catalog::read(client)))
            }
        }
    }

    fn change(self, client: &DshClient) -> Result<(Change, Option<Change>), DshApiError> {
        let change = match self {
            Self::ToggleEntry { id, patch, enabled } => {
                if !entries(client)?.iter().any(|row| {
                    row.entry_id == id
                        && row.patch_id.as_deref() == Some(&patch)
                        && row.writable()
                        && row.enabled != enabled
                }) {
                    return Err(error("plugin-stale"));
                }
                client.call(
                    "pluginManager/setPluginEnabled",
                    json!({"id": id, "enabled": enabled}),
                )?
            }
            Self::ToggleBundle {
                name,
                version,
                enabled,
            } => {
                let current = bundle(client, &name, version.as_deref())?;
                if !current.usable()
                    || current.read_only_reason.is_some()
                    || current.enabled == enabled
                {
                    return Err(error("plugin-stale"));
                }
                client.call(
                    "pluginManager/setBundleEnabled",
                    json!({"name": name, "enabled": enabled}),
                )?
            }
            Self::Remove {
                name,
                version,
                installed,
            } => {
                let current = bundle(client, &name, version.as_deref())?;
                if !current.removable
                    || current.installed != installed
                    || current.read_only_reason.is_some()
                {
                    return Err(error("plugin-stale"));
                }
                client
                    .with_timeout(std::time::Duration::from_secs(180))
                    .call("pluginManager/removeBundle", json!({"name": name}))?
            }
            Self::Install { reviewed, request } => {
                return install(client, reviewed, request).map(|result| (result, None));
            }
            Self::Update {
                name,
                from,
                target,
                registry,
                request,
            } => {
                let current = bundle(client, &name, Some(&from))?;
                if current.update.as_deref() != Some("registry") {
                    return Err(error("plugin-stale"));
                }
                let result: UpdateResult = decode(client.with_timeout(std::time::Duration::from_secs(180))
                    .call("pluginManager/updateBundle", json!({"name": name, "version": target, "options": {"registry": registry, "requestId": request}}))?)?;
                return Ok((result.result, result.restore));
            }
            _ => return Err(error("plugin-invalid-action")),
        };
        decode(change).map(|change| (change, None))
    }
}

fn inspect(
    client: &DshClient,
    spec: String,
    known: Option<(String, String)>,
) -> Result<Reviewed, DshApiError> {
    let inspected: Inspection =
        decode(client.call("pluginManager/inspect", json!({"spec": spec}))?)?;
    match inspected {
        Inspection::Accepted {
            name,
            version,
            description,
            bundle,
            registry,
            host,
            kind,
        } if bundle != Some(false) => {
            let (name, version) = if let Some((known_name, known_version)) = known {
                if name.as_ref().is_some_and(|actual| actual != &known_name)
                    || version
                        .as_ref()
                        .is_some_and(|actual| actual != &known_version)
                {
                    return Err(error("plugin-stale"));
                }
                (Some(known_name), Some(known_version))
            } else {
                (name, version)
            };
            let via = host.or_else(|| (kind == "registry").then(|| registry.clone()).flatten());
            Ok(Reviewed {
                spec,
                name,
                version,
                via,
                kind,
                registry,
                description,
            })
        }
        Inspection::Refused { problem } => Err(error(&format!("plugin-inspect-{problem}"))),
        _ => Err(error("plugin-inspect-not-a-bundle")),
    }
}

fn install(client: &DshClient, reviewed: Reviewed, request: String) -> Result<Change, DshApiError> {
    let mut options = json!({"enabled": false, "saveExact": true, "requestId": request, "registry": reviewed.registry});
    if let (Some(name), Some(version)) = (reviewed.name, reviewed.version) {
        options["expected"] = json!({"name": name, "version": version});
    }
    let client = client.with_timeout(std::time::Duration::from_secs(180));
    match client.call(
        "pluginManager/installBundle",
        json!({"spec": reviewed.spec, "options": options}),
    ) {
        Ok(value) => decode(value),
        Err(first) if matches!(first.code.as_str(), "transport" | "protocol") => {
            let value = client
                .call(
                    "pluginManager/waitForInstall",
                    json!({"requestId": request}),
                )
                .map_err(|_| error("plugin-outcome-unknown"))?;
            if value.is_null() {
                return Err(error("plugin-outcome-unknown"));
            }
            decode(value)
        }
        Err(error) => Err(error),
    }
}

fn bundle(client: &DshClient, name: &str, version: Option<&str>) -> Result<Bundle, DshApiError> {
    bundles(client)?
        .into_iter()
        .find(|row| row.name == name && row.version.as_deref() == version)
        .ok_or_else(|| error("plugin-stale"))
}

fn decode<T: serde::de::DeserializeOwned>(value: Value) -> Result<T, DshApiError> {
    serde_json::from_value(value).map_err(|_| error("protocol"))
}

fn error(code: &str) -> DshApiError {
    DshApiError {
        code: code.into(),
        message: "DSH plugin operation was refused or not confirmed".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plugin_manager_distinguishes_persistence_from_runtime_application() {
        let receipt: Change = decode(json!({
            "changed": true, "application": "restart-required", "target": "fixture", "stage": "enable"
        })).unwrap();
        assert!(receipt.changed);
        assert!(matches!(receipt.application, Application::RestartRequired));
    }

    #[test]
    fn plugin_manager_uses_requested_package_translation() {
        let text: Text = decode(json!({"en":"English", "zh-hant":"繁體"})).unwrap();
        assert_eq!(text.resolve("zh-Hant"), Some("繁體"));
        assert_eq!(text.resolve("zh-Hans"), Some("English"));
    }
}
