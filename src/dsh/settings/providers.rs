use super::{DshApiError, DshClient, Namespace, Snapshot, decode};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

pub(crate) mod create;

#[derive(Debug, Default)]
pub(crate) struct Catalog {
    pub(super) entries: Vec<Provider>,
    pub(super) credentials: BTreeMap<String, Credential>,
    pub(crate) incomplete: bool,
    pub(super) has_legacy_web: bool,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Provider {
    pub(crate) provider: String,
    pub(crate) display_name: String,
    pub(crate) settings_ns: String,
    pub(crate) settings_path: Vec<String>,
    #[serde(default)]
    native_auth: NativeAuth,
}

#[derive(Debug, Default, Deserialize)]
struct NativeAuth {
    env: Vec<String>,
}

#[derive(Clone, Copy, Debug, Deserialize)]
pub(crate) struct Credential {
    pub(crate) configured: bool,
    pub(crate) writable: bool,
}

pub(crate) struct CredentialRow<'a> {
    pub(crate) provider: &'a str,
    pub(crate) reference: String,
    pub(crate) status: Option<Credential>,
}

impl Catalog {
    #[cfg(test)]
    pub(crate) fn test_directory(entries: Value) -> Self {
        Self {
            entries: decode(entries).unwrap(),
            ..Self::default()
        }
    }

    pub(crate) fn read(client: &DshClient, snapshot: &Snapshot) -> Result<Self, DshApiError> {
        let entries = decode(client.call("llm/listConfigurableProviders", json!({}))?)?;
        let mut catalog = Self {
            entries,
            ..Self::default()
        };
        let refs = catalog
            .entries
            .iter()
            .flat_map(|provider| {
                let section = snapshot
                    .namespaces
                    .iter()
                    .find(|row| row.ns == provider.settings_ns);
                provider.references(section)
            })
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect::<Vec<_>>();
        for batch in refs.chunks(64) {
            match describe_credentials(client, batch) {
                Ok(status) => catalog.credentials.extend(status),
                Err(_) => catalog.incomplete = true,
            }
        }
        Ok(catalog)
    }

    pub(crate) fn sections(&self) -> impl Iterator<Item = &str> {
        self.entries.iter().map(|row| row.settings_ns.as_str())
    }

    pub(crate) fn discovery_route(&self, namespace: &str, path: &[String]) -> Option<&str> {
        self.entries
            .iter()
            .find(|provider| provider.settings_ns == namespace && provider.settings_path == path)
            .map(|provider| provider.provider.as_str())
    }

    pub(crate) fn is_model_list(&self, namespace: &str, path: &[String]) -> bool {
        let Some((field, route)) = path.split_last() else {
            return false;
        };
        field == "models"
            && self.entries.iter().any(|provider| {
                provider.settings_ns == namespace && provider.settings_path == route
            })
    }

    pub(crate) fn rows<'a>(&'a self, section: &Namespace) -> Vec<CredentialRow<'a>> {
        let model_refs = self
            .entries
            .iter()
            .filter(|provider| provider.settings_ns == section.ns)
            .flat_map(|provider| {
                provider
                    .references(Some(section))
                    .into_iter()
                    .map(move |reference| CredentialRow {
                        provider: &provider.display_name,
                        status: self.credentials.get(&reference).copied(),
                        reference,
                    })
            });
        let web_ref = (self.has_legacy_web && section.ns == super::web::LEGACY_NS)
            .then(|| legacy_reference(section))
            .flatten()
            .map(|reference| CredentialRow {
                provider: "DeepSeek",
                reference: reference.to_owned(),
                status: self.credentials.get(reference).copied(),
            });
        model_refs.chain(web_ref).collect()
    }

    pub(super) fn read_legacy_web_key(
        &mut self,
        client: &DshClient,
        snapshot: &Snapshot,
        directory: &super::web::Directory,
    ) {
        use super::web::{LEGACY_NS, LEGACY_PROVIDER};
        if !directory.search.iter().any(|row| row.id == LEGACY_PROVIDER) {
            return;
        }
        let Some(section) = snapshot
            .namespaces
            .iter()
            .find(|section| section.ns == LEGACY_NS)
        else {
            return;
        };
        self.has_legacy_web = true;
        let Some(reference) = legacy_reference(section) else {
            return;
        };
        if !self.credentials.contains_key(reference) {
            match describe_credentials(client, &[reference.to_owned()]) {
                Ok(status) => self.credentials.extend(status),
                Err(_) => self.incomplete = true,
            }
        }
    }

    pub(crate) fn update_credential(&mut self, reference: String, credential: Credential) {
        self.credentials.insert(reference, credential);
    }
}

impl Provider {
    fn references(&self, section: Option<&Namespace>) -> Vec<String> {
        if self.provider == "deepseek-account" {
            return Vec::new();
        }
        if let Some(reference) = section
            .and_then(|section| Namespace::locate(&section.value, &self.settings_path))
            .and_then(|profile| profile.get("apiKeyEnv"))
            .and_then(Value::as_str)
            .filter(|reference| !reference.is_empty())
        {
            return valid_reference(reference)
                .then(|| reference.to_owned())
                .into_iter()
                .collect();
        }
        self.native_auth
            .env
            .iter()
            .filter(|reference| valid_reference(reference))
            .cloned()
            .collect()
    }
}

fn legacy_reference(section: &Namespace) -> Option<&str> {
    let reference = section.value["apiKeyEnv"]
        .as_str()
        .filter(|value| !value.is_empty())
        .unwrap_or("DEEPSEEK_API_KEY");
    valid_reference(reference).then_some(reference)
}

fn valid_reference(reference: &str) -> bool {
    let mut bytes = reference.bytes();
    bytes
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == b'_')
        && bytes.all(|c| c.is_ascii_alphanumeric() || c == b'_')
}

pub(crate) fn describe_credentials(
    client: &DshClient,
    refs: &[String],
) -> Result<BTreeMap<String, Credential>, DshApiError> {
    decode(client.call("credentials/describe", json!({"refs": refs}))?)
}

pub(crate) fn write_credential(
    client: &DshClient,
    reference: &str,
    value: Option<String>,
) -> Result<Credential, DshApiError> {
    if !valid_reference(reference) {
        return Err(error("credential/rejected"));
    }
    let result = match value {
        Some(value) => client.call("credentials/set", json!({"ref": reference, "value": value})),
        None => client.call("credentials/unset", json!({"ref": reference})),
    };
    // Provider errors can include configuration input. Never forward them from
    // a credential operation to the frontend, diagnostics or history.
    result.map_err(|failure| match failure.code.as_str() {
        "credential/rejected" | "gateway/bad-request" => error("credential/rejected"),
        _ => error("credential/unknown"),
    })?;
    describe_credentials(client, &[reference.to_owned()])
        .ok()
        .and_then(|mut rows| rows.remove(reference))
        .ok_or_else(|| error("credential/unknown"))
}

fn error(code: &str) -> DshApiError {
    DshApiError {
        code: code.into(),
        message: "credential operation was not confirmed".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn web_key_status_does_not_follow_a_previous_settings_reference() {
        let mut catalog = Catalog {
            has_legacy_web: true,
            ..Catalog::default()
        };
        catalog.update_credential(
            "OLD_KEY".to_owned(),
            Credential {
                configured: true,
                writable: true,
            },
        );
        let namespace: Namespace = decode(json!({
            "ns": "web-search-deepseek",
            "value": {"apiKeyEnv": "NEW_KEY"},
            "revision": 1,
            "secrets": [],
        }))
        .unwrap();
        let rows = catalog.rows(&namespace);
        assert_eq!(rows[0].reference, "NEW_KEY");
        assert!(rows[0].status.is_none());
    }

    #[test]
    fn named_provider_credential_follows_host_profile_and_oauth_is_excluded() {
        let mut provider: Provider = decode(json!({
            "provider": "example",
            "displayName": "Example",
            "settingsNs": "llm-pi-ai",
            "settingsPath": ["providers", "route.with.dot"],
            "nativeAuth": {"env": ["DEFAULT_KEY"]},
        }))
        .unwrap();
        let namespace: Namespace = decode(json!({
            "ns": "llm-pi-ai",
            "value": {"providers": {"route.with.dot": {"apiKeyEnv": "CUSTOM_KEY"}}},
            "revision": 0,
            "secrets": [],
        }))
        .unwrap();
        assert_eq!(provider.references(None), ["DEFAULT_KEY"]);
        assert_eq!(provider.references(Some(&namespace)), ["CUSTOM_KEY"]);
        provider.provider = "deepseek-account".into();
        assert!(provider.references(Some(&namespace)).is_empty());
    }
}
