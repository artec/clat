use super::*;

pub(crate) const NAMESPACE: &str = "llm-pi-ai";

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DiscoverModel {
    pub(crate) id: String,
    pub(crate) name: Option<String>,
    pub(crate) context_window: Option<u64>,
    pub(crate) max_tokens: Option<u64>,
    pub(crate) input_modalities: Option<Vec<String>>,
}

impl DiscoverModel {
    pub(crate) fn declaration(&self) -> Value {
        let mut value = serde_json::Map::new();
        value.insert("id".into(), json!(self.id));
        for (field, entry) in [
            ("name", self.name.as_ref().map(|s| json!(s))),
            ("contextWindow", self.context_window.map(|n| json!(n))),
            ("maxTokens", self.max_tokens.map(|n| json!(n))),
            (
                "input",
                self.input_modalities.as_ref().map(|items| json!(items)),
            ),
        ] {
            if let Some(entry) = entry {
                value.insert(field.into(), entry);
            }
        }
        Value::Object(value)
    }
}

pub(crate) struct Endpoint {
    pub(crate) base_url: String,
    pub(crate) protocol: String,
}

impl Endpoint {
    pub(crate) fn valid(&self) -> bool {
        url::Url::parse(&self.base_url).is_ok_and(|url| {
            matches!(url.scheme(), "http" | "https")
                && url.host().is_some()
                && url.username().is_empty()
                && url.password().is_none()
                && url.fragment().is_none()
        })
    }
}

pub(crate) struct NewProvider {
    pub(crate) revision: u64,
    pub(crate) route: String,
    pub(crate) name: String,
    pub(crate) endpoint: Endpoint,
    pub(crate) models: Vec<Value>,
    pub(crate) key: String,
}

impl NewProvider {
    pub(crate) fn valid(&self) -> bool {
        valid_route(&self.route)
            && self.endpoint.valid()
            && !self.models.is_empty()
            && (self.endpoint.protocol != "google-generative-ai" || !self.key.is_empty())
    }

    pub(crate) fn apply(self, client: &DshClient) -> Result<super::super::Reply, DshApiError> {
        let snapshot = super::super::describe(client)?;
        let namespace = snapshot
            .namespaces
            .iter()
            .find(|ns| ns.ns == NAMESPACE)
            .ok_or_else(|| error("settings/rejected"))?;
        validate_create(&self, namespace, snapshot.writable)?;
        let entries: Vec<Provider> =
            decode(client.call("llm/listConfigurableProviders", json!({}))?)?;
        if entries.iter().any(|entry| entry.provider == self.route) {
            return Err(error("settings/conflict"));
        }
        let reference = (!self.key.is_empty()).then(|| key_reference(&self.route));
        if let Some(reference) = &reference
            && describe_credentials(client, std::slice::from_ref(reference))?
                .get(reference)
                .is_some_and(|status| status.configured || !status.writable)
        {
            return Err(error("credential/rejected"));
        }
        let mut profile = json!({
            "api": self.endpoint.protocol,
            "baseURL": self.endpoint.base_url,
            "models": self.models,
        });
        if !self.name.is_empty() {
            profile["displayName"] = json!(self.name);
        }
        if let Some(reference) = &reference {
            profile["apiKeyEnv"] = json!(reference);
        }
        super::super::mutate(
            client,
            NAMESPACE,
            self.revision,
            &["providers".into(), self.route],
            super::super::Operation::Set(profile),
        )?;
        let missing = reference
            .filter(|reference| write_credential(client, reference, Some(self.key)).is_err());
        Ok(super::super::Reply::ProviderCreated { missing })
    }
}

fn validate_create(
    draft: &NewProvider,
    namespace: &Namespace,
    writable: bool,
) -> Result<(), DshApiError> {
    if draft.revision != namespace.revision
        || namespace.value["providers"].get(&draft.route).is_some()
    {
        return Err(error("settings/conflict"));
    }
    if !writable || !draft.valid() || !protocols(namespace).contains(&draft.endpoint.protocol) {
        return Err(error("settings/rejected"));
    }
    Ok(())
}

fn valid_route(route: &str) -> bool {
    !route.is_empty()
        && route.len() <= 64
        && route.as_bytes()[0].is_ascii_lowercase()
        && route.split('-').all(|part| {
            !part.is_empty()
                && part
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
        })
}

fn key_reference(route: &str) -> String {
    format!("{}_API_KEY", route.replace('-', "_").to_ascii_uppercase())
}

pub(crate) fn protocols(namespace: &Namespace) -> Vec<String> {
    let schema = &namespace.schema;
    let resolve = |id: &Value| schema["refs"].get(id.as_u64()?.to_string());
    let choices = resolve(&schema["uid"])
        .and_then(|root| resolve(&root["dict"]["providers"]))
        .and_then(|providers| resolve(&providers["inner"]))
        .and_then(|provider| resolve(&provider["dict"]["api"]))
        .and_then(|api| api["list"].as_array());
    choices
        .into_iter()
        .flatten()
        .filter_map(|id| resolve(id)?.get("value")?.as_str().map(str::to_owned))
        .collect()
}

pub(crate) fn discover(
    client: &DshClient,
    namespace: String,
    request: Value,
) -> Result<Vec<DiscoverModel>, DshApiError> {
    // A provider may echo headers or credentials in errors. Keep the host's
    // refusal separate from any user-facing diagnostic text.
    let reply = client
        .call(
            "llm/discoverModels",
            json!({"settingsNs": namespace, "request": request}),
        )
        .map_err(|_| error("llm/model-discovery-rejected"))?;
    decode(reply)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn custom_provider_protocols_come_from_the_host_schema() {
        let namespace: Namespace = decode(json!({
            "ns": NAMESPACE, "revision": 1, "value": {}, "secrets": [],
            "schema": {"uid":1,"refs":{
                "1":{"dict":{"providers":2}},
                "2":{"inner":3},
                "3":{"dict":{"api":4}},
                "4":{"list":[5,6]},
                "5":{"value":"openai-completions"},
                "6":{"value":"host-added-protocol"}
            }}
        }))
        .unwrap();
        assert_eq!(
            protocols(&namespace),
            ["openai-completions", "host-added-protocol"]
        );
    }

    #[test]
    fn discovered_model_can_be_saved_without_fabricating_capacities() {
        let model: DiscoverModel = decode(json!({
            "id":"model-a","inputModalities":["text","image"],"maxTokens":4096
        }))
        .unwrap();
        assert_eq!(
            model.declaration(),
            json!({
                "id":"model-a","input":["text","image"],"maxTokens":4096
            })
        );
    }
}
