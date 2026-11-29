//! Read-only Host summary for configured provider accounts.
use super::console_quota::{ConsoleQuota, console_provider};
use super::run_execution::handoff_models::allowance_provider;
use super::*;
use crate::providers::{AllowanceItem, ProviderAllowance};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct AccountAllowance {
    pub provider: String,
    pub item: Option<AllowanceItem>,
}

impl AccountAllowance {
    /// Use the same catalog data and first occurrence as the Models settings page.
    pub fn model_catalog_vendor(&self) -> Option<(usize, &'static str)> {
        let provider = vendor_provider(&self.provider);
        crate::presets::MODEL_PRESETS
            .iter()
            .enumerate()
            .find(|(_, preset)| {
                console_provider(preset.endpoint)
                    .or_else(|| {
                        crate::providers::direct_allowance_provider_for_endpoint(preset.endpoint)
                    })
                    .map(vendor_provider)
                    == Some(provider)
            })
            .map(|(position, preset)| (position, preset.vendor))
    }
}

fn vendor_provider(provider: &str) -> &str {
    // The Models page groups both Qwen entry points under Qwen Token Plan.
    if provider == "qianwen" {
        "bailian"
    } else {
        provider
    }
}

type Route = (crate::ModelConfig, crate::ProviderCredentials);

pub(crate) struct AccountAllowances {
    accounts: BTreeMap<&'static str, Vec<Route>>,
    console: ConsoleQuota,
    monitor: Option<Arc<dyn MonitorService>>,
}

impl TrustedProjectApplication {
    pub(crate) fn account_allowances(&self) -> Result<AccountAllowances, ApplicationError> {
        let routes = std::iter::once(self.model_state()?).chain(
            self.configured_model_routes()?
                .map(|(_, config, keys)| (config, keys)),
        );
        Ok(AccountAllowances {
            accounts: configured_accounts(routes, &self.control),
            console: self.console_quota(),
            monitor: self.monitor.clone(),
        })
    }
}

fn configured_accounts(
    routes: impl IntoIterator<Item = Route>,
    control: &ControlStorage,
) -> BTreeMap<&'static str, Vec<Route>> {
    let mut seen = HashSet::new();
    let mut accounts = BTreeMap::<_, Vec<_>>::new();
    for (config, keys) in routes {
        let Some(provider) = allowance_provider(&config, &keys, control) else {
            continue;
        };
        let identity = if console_provider(&config.endpoint).is_some() {
            (provider, String::new(), String::new())
        } else {
            let Ok(url) = url::Url::parse(&config.endpoint) else {
                continue;
            };
            let key = keys.value(0).unwrap_or_default().trim();
            (provider, url.origin().ascii_serialization(), key.to_owned())
        };
        if seen.insert(identity) {
            accounts
                .entry(vendor_provider(provider))
                .or_default()
                .push((config, keys));
        }
    }
    accounts
}

impl AccountAllowances {
    pub(crate) fn refresh(self) -> Vec<AccountAllowance> {
        // Different providers can answer independently. Reusing their quota readers
        // keeps provider I/O outside the application and Host routing locks.
        std::thread::scope(|scope| {
            let reader = &self;
            self.accounts
                .iter()
                .map(|(&provider, routes)| {
                    scope.spawn(move || reader.read_provider(provider, routes))
                })
                .collect::<Vec<_>>()
                .into_iter()
                .map(|worker| worker.join().expect("allowance worker"))
                .collect()
        })
    }

    fn read_provider(&self, provider: &'static str, routes: &[Route]) -> AccountAllowance {
        let values = routes.iter().map(|(config, keys)| {
            if let Some(console) = console_provider(&config.endpoint) {
                self.console
                    .wait_for_allowance(console, true, &crate::CancelToken::new())
            } else {
                self.monitor.as_ref().map_or_else(
                    || ProviderAllowance::state("unavailable"),
                    |monitor| monitor.goal_allowance(config, keys, true),
                )
            }
        });
        AccountAllowance {
            provider: provider.into(),
            item: summary(values),
        }
    }
}

fn summary(values: impl IntoIterator<Item = ProviderAllowance>) -> Option<AllowanceItem> {
    let mut balance = None;
    let mut quota: Option<(f64, AllowanceItem)> = None;
    let rank = |percent: f64, item: &AllowanceItem| {
        (
            item.window_hours != Some(5),
            percent,
            item.reset_at.unwrap_or(u64::MAX),
        )
    };
    for item in values
        .into_iter()
        .filter(|value| value.status == "available")
        .flat_map(|value| value.items)
    {
        let Ok(number) = item.value.parse::<f64>() else {
            continue;
        };
        if !number.is_finite() {
            continue;
        }
        match (item.kind.as_str(), item.unit.as_deref()) {
            ("quota", Some("%")) if (0.0..=100.0).contains(&number) => {
                if quota
                    .as_ref()
                    .is_none_or(|(old, current)| rank(number, &item) < rank(*old, current))
                {
                    quota = Some((number, item));
                }
            }
            ("money", Some(unit)) if !unit.is_empty() && balance.is_none() => {
                balance = Some(item);
            }
            _ => {}
        }
    }
    quota.map(|(_, item)| item).or(balance)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn account_allowance_keeps_reset_attached_to_the_limiting_window() {
        let quota = |value: &str, reset_at| AllowanceItem {
            kind: "quota".into(),
            value: value.into(),
            unit: Some("%".into()),
            reset_at: Some(reset_at),
            ..Default::default()
        };
        let tightest = quota("18", 42);
        let item = summary([ProviderAllowance {
            status: "available".into(),
            items: vec![quota("99", 23), tightest.clone(), quota("18", 81)],
            ..Default::default()
        }]);
        assert_eq!(item, Some(tightest));
    }

    #[test]
    fn account_allowance_prefers_the_five_hour_window_over_a_lower_monthly_balance() {
        let allowance = ProviderAllowance {
            status: "available".into(),
            items: [
                (5, "99", 1_790_018_000_000),
                (168, "68", 1_790_604_800_000),
                (720, "43", 1_792_592_000_000),
            ]
            .into_iter()
            .map(|(window, percent, reset)| AllowanceItem {
                kind: "quota".into(),
                value: percent.into(),
                unit: Some("%".into()),
                reset_at: Some(reset),
                window_hours: Some(window),
            })
            .collect(),
            ..Default::default()
        };
        let shown = summary([allowance]).unwrap();
        assert_eq!(shown.window_hours, Some(5));
        assert_eq!(shown.value, "99");
        assert_eq!(shown.reset_at, Some(1_790_018_000_000));
    }

    #[test]
    fn account_allowance_vendor_names_and_order_follow_model_catalog() {
        let vendor = |provider: &str| {
            AccountAllowance {
                provider: provider.into(),
                item: None,
            }
            .model_catalog_vendor()
            .unwrap()
        };
        let mut rows = ["opencode", "tencent", "qianwen", "kimi", "glm", "deepseek"].map(vendor);
        rows.sort();
        assert_eq!(
            rows.map(|(_, name)| name).as_slice(),
            crate::presets::preset_vendors()
        );
        assert_eq!(vendor("qianwen"), vendor("bailian"));
    }

    #[test]
    fn account_allowance_discovers_inactive_presets_and_deduplicates_models() {
        let (storage, root) = crate::test_support::roots("tray-allowance-accounts");
        std::fs::create_dir_all(&root).unwrap();
        let app =
            super::super::BootstrapApplication::open(crate::Project::new(&root), storage.clone())
                .unwrap()
                .authorize_and_mount(crate::ProjectAuthorization::grant())
                .unwrap();
        let config = crate::ModelConfig {
            endpoint: "https://api.deepseek.com/v1".into(),
            ..Default::default()
        };
        let mut keys = crate::ProviderCredentials::for_protocol(config.protocol);
        keys.set_value(0, "deepseek-fixture".into());
        app.config.save_model_state(&config, &keys).unwrap();
        app.config.save_profile("another", &config, &keys).unwrap();
        let kimi =
            crate::presets::vendor_credential_slot("https://api.kimi.com/coding/v1").unwrap();
        keys.set_value(0, "kimi-fixture".into());
        app.config.upsert_vendor_key(kimi, &keys).unwrap();
        let accounts = app.account_allowances().unwrap().accounts;
        assert_eq!(
            accounts.keys().copied().collect::<Vec<_>>(),
            ["deepseek", "kimi"]
        );
        assert_eq!(accounts["deepseek"].len(), 1);
        assert_eq!(accounts["kimi"].len(), 1);
        drop(app);
        crate::test_support::cleanup_tree(&storage);
        crate::test_support::cleanup_tree(&root);
    }
}
