use serde::Deserialize;
use serde_json::{Value, json};

use super::{DshApiError, DshClient, Namespace, Operation, decode};

pub(crate) const SELECTION_NS: &str = "web";
pub(crate) const API_NS: &str = "web-deepseek-api";
pub(crate) const LEGACY_NS: &str = "web-search-deepseek";
pub(super) const LEGACY_PROVIDER: &str = "deepseek-official";

#[derive(Debug, Deserialize)]
pub(crate) struct Directory {
    pub(crate) search: Vec<Provider>,
    pub(crate) fetch: Vec<Provider>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct Provider {
    pub(crate) id: String,
    pub(crate) title: Option<String>,
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub(crate) enum Field {
    Search,
    Fetch,
    SearchBilling,
    FetchBilling,
    Count,
    BaseUrl,
    MaxUses,
}

impl Field {
    pub(crate) fn from_path(ns: &str, path: &[String]) -> Option<Self> {
        let [key] = path else { return None };
        match (ns, key.as_str()) {
            (SELECTION_NS, "searchProvider") => Some(Self::Search),
            (SELECTION_NS, "fetchProvider") => Some(Self::Fetch),
            (API_NS, "searchBilling") => Some(Self::SearchBilling),
            (API_NS, "fetchBilling") => Some(Self::FetchBilling),
            (API_NS, "count") => Some(Self::Count),
            (LEGACY_NS, "baseURL") => Some(Self::BaseUrl),
            (LEGACY_NS, "maxUses") => Some(Self::MaxUses),
            _ => None,
        }
    }

    pub(crate) fn is_provider(self) -> bool {
        matches!(self, Self::Search | Self::Fetch)
    }

    pub(crate) fn billing_locked(self, namespace: &Namespace) -> bool {
        let keys = match self {
            Self::SearchBilling => ["searchBaseURL", "searchApiKeyEnv"],
            Self::FetchBilling => ["fetchBaseURL", "fetchApiKeyEnv"],
            _ => return false,
        };
        keys.iter().any(|key| {
            namespace.value[key]
                .as_str()
                .is_some_and(|value| !value.is_empty())
        })
    }
}

impl Directory {
    pub(crate) fn read(client: &DshClient) -> Result<Self, DshApiError> {
        decode(client.call("web/listProviders", json!({}))?)
    }

    pub(crate) fn providers(&self, field: Field) -> &[Provider] {
        match field {
            Field::Search => &self.search,
            Field::Fetch => &self.fetch,
            _ => &[],
        }
    }
}

pub(super) fn check_provider(
    client: &DshClient,
    ns: &str,
    path: &[String],
    operation: &Operation,
) -> Result<(), DshApiError> {
    let (Some(field), Operation::Set(Value::String(id))) = (Field::from_path(ns, path), operation)
    else {
        return Ok(());
    };
    if !field.is_provider()
        || Directory::read(client)?
            .providers(field)
            .iter()
            .any(|row| &row.id == id)
    {
        return Ok(());
    }
    Err(DshApiError {
        code: "settings/rejected".into(),
        message: "the selected web provider is no longer registered".into(),
    })
}
