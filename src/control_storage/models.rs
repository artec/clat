//! Model activation is one settings commit, including its profile pointer.
//! Multiple project scopes must never observe another scope's half-activation.
use super::*;

/// 厂商档案的逐模型设置表（模型名 → 设置）。
pub(crate) type ProfileModelSettingsMap =
    std::collections::BTreeMap<String, settings::ProfileModelSettings>;

impl ControlStorage {
    /// Setup commits the profile, active route and pointer in one atomic file write.
    pub(crate) fn save_and_activate_profile(
        &self,
        name: &str,
        config: &ModelConfig,
        credentials: &ProviderCredentials,
    ) -> Result<(), ControlError> {
        if !valid_profile_name(name) {
            return Err(control_error("invalid profile name"));
        }
        let config_snapshot = config.clone();
        let (config, runtime) = encode_config_pair(config, credentials)?;
        self.commit(
            self.lock(),
            |state| settings::save_settings(&self.dir, &self.root, &state.settings),
            |state| {
                let now = timestamp::now_iso8601();
                let created_at = state
                    .settings
                    .profiles
                    .get(name)
                    .map(|row| row.created_at.clone())
                    .unwrap_or_else(|| now.clone());
                let next_model = profile_model_id(&config);
                let models =
                    retained_profile_models(state.settings.profiles.get(name), &next_model);
                let model_settings = retained_profile_model_settings(
                    state.settings.profiles.get(name),
                    &config_snapshot,
                    &next_model,
                );
                state.settings.profiles.insert(
                    name.into(),
                    settings::ProfileRow {
                        config: config.clone(),
                        runtime: runtime.clone(),
                        models,
                        model_settings,
                        created_at,
                        updated_at: now.clone(),
                    },
                );
                state.settings.model_state = Some(settings::ModelStateRow {
                    config,
                    runtime,
                    active_profile: Some(name.into()),
                    updated_at: now,
                });
            },
        )
    }

    /// 同槽保存（save ≠ activate，见 host_tests `save does not activate`
    /// 家族）：活跃槽的运行时凭据跟随档案刷新（密钥轮换不脱钩），
    /// 但配置一律不动——参数生效只走显式激活。
    pub(crate) fn refresh_active_runtime(
        &self,
        name: &str,
    ) -> Result<Option<()>, ControlError> {
        let name = name.trim();
        let state = self.lock();
        let active = state
            .settings
            .model_state
            .as_ref()
            .is_some_and(|row| row.active_profile.as_deref() == Some(name));
        if !active {
            return Ok(None);
        }
        let Some(profile) = state.settings.profiles.get(name) else {
            return Ok(None);
        };
        let runtime = profile.runtime.clone();
        self.commit(
            state,
            |state| settings::save_settings(&self.dir, &self.root, &state.settings),
            |state| {
                if let Some(row) = state.settings.model_state.as_mut() {
                    row.runtime = runtime;
                }
            },
        )?;
        Ok(Some(()))
    }

    pub(crate) fn activate_profile(
        &self,
        name: &str,
    ) -> Result<Option<(ModelConfig, ProviderCredentials)>, ControlError> {
        let name = name.trim();
        let state = self.lock();
        let Some(profile) = state.settings.profiles.get(name) else {
            return Ok(None);
        };
        let pair = decode_config_pair(&profile.config, &profile.runtime)?;
        let row = settings::ModelStateRow {
            config: profile.config.clone(),
            runtime: profile.runtime.clone(),
            active_profile: Some(name.to_owned()),
            updated_at: timestamp::now_iso8601(),
        };
        self.commit(
            state,
            |state| settings::save_settings(&self.dir, &self.root, &state.settings),
            |state| state.settings.model_state = Some(row.clone()),
        )?;
        Ok(pair)
    }

    pub(crate) fn delete_profile_with_fallback(&self, name: &str) -> Result<(), ControlError> {
        let name = name.trim();
        if is_vendor_slot(name) {
            return Err(control_error("profile name prefix `vendor:` is reserved"));
        }
        let state = self.lock();
        let active = state
            .settings
            .model_state
            .as_ref()
            .and_then(|row| row.active_profile.as_deref())
            == Some(name);
        let replacement = if active {
            Some(fallback_row(&state, name)?)
        } else {
            None
        };
        self.commit(
            state,
            |state| settings::save_settings(&self.dir, &self.root, &state.settings),
            |state| {
                state.settings.profiles.remove(name);
                clear_utility_profile(&mut state.settings, name);
                if let Some(row) = &replacement {
                    state.settings.model_state = Some(row.clone());
                }
            },
        )
    }

    /// A single vendor-level preference survives model switching, profile
    /// activation and Host restart. Updates use the existing atomic settings
    /// commit, without requiring a second model-state write.
    pub(crate) fn kimi_tier(&self) -> settings::KimiTier {
        self.lock().settings.kimi_tier
    }

    pub(crate) fn set_kimi_tier(&self, tier: settings::KimiTier) -> Result<(), ControlError> {
        self.commit(
            self.lock(),
            |state| settings::save_settings(&self.dir, &self.root, &state.settings),
            |state| state.settings.kimi_tier = tier,
        )
    }

    pub(crate) fn hy_tier(&self) -> settings::HyTier {
        self.lock().settings.hy_tier
    }

    pub(crate) fn set_hy_tier(&self, tier: settings::HyTier) -> Result<(), ControlError> {
        self.commit(
            self.lock(),
            |state| settings::save_settings(&self.dir, &self.root, &state.settings),
            |state| state.settings.hy_tier = tier,
        )
    }

    pub(crate) fn goal_handoff(&self) -> Option<crate::goal::HandoffSettings> {
        self.lock().settings.goal_handoff.clone()
    }

    pub(crate) fn set_goal_handoff(
        &self,
        value: Option<crate::goal::HandoffSettings>,
    ) -> Result<(), ControlError> {
        self.commit(
            self.lock(),
            |state| settings::save_settings(&self.dir, &self.root, &state.settings),
            |state| state.settings.goal_handoff = value,
        )
    }

    pub(crate) fn model_activation(&self) -> crate::activation::ModelActivationSettings {
        self.lock().settings.model_activation.clone()
    }

    pub(crate) fn set_model_activation(
        &self,
        value: crate::activation::ModelActivationSettings,
    ) -> Result<(), ControlError> {
        self.commit(
            self.lock(),
            |state| settings::save_settings(&self.dir, &self.root, &state.settings),
            |state| state.settings.model_activation = value,
        )
    }

    pub(crate) fn utility_settings(&self) -> Result<settings::UtilitySettingsRow, ControlError> {
        let state = self.lock();
        let utility = state.settings.utility.clone();
        if let Some(profile) = utility.profile.as_deref()
            && !state.settings.profiles.contains_key(profile)
        {
            return Err(control_error("utility profile does not exist"));
        }
        Ok(utility)
    }

    pub(crate) fn set_utility_settings(
        &self,
        utility: settings::UtilitySettingsRow,
    ) -> Result<(), ControlError> {
        let state = self.lock();
        if let Some(profile) = utility.profile.as_deref()
            && (!valid_profile_name(profile) || !state.settings.profiles.contains_key(profile))
        {
            return Err(control_error("utility profile does not exist"));
        }
        self.commit(
            state,
            |state| settings::save_settings(&self.dir, &self.root, &state.settings),
            |state| state.settings.utility = utility,
        )
    }
}

pub(super) fn clear_utility_profile(settings: &mut settings::SettingsFile, removed: &str) {
    if settings.utility.profile.as_deref() == Some(removed) {
        settings.utility.profile = None;
    }
}

impl ControlStorage {
    pub(crate) fn load_profile_catalog(
        &self,
        name: &str,
    ) -> Result<Option<(Vec<String>, ProfileModelSettingsMap)>, ControlError> {
        let state = self.lock();
        let Some(row) = state.settings.profiles.get(name.trim()) else {
            return Ok(None);
        };
        Ok(Some((row.models.clone(), row.model_settings.clone())))
    }

    /// 原子提交自定义厂商配置、凭据及完整逐模型列表和独立参数表。
    pub(crate) fn save_profile_catalog(
        &self,
        name: &str,
        config: &ModelConfig,
        runtime: &ProviderCredentials,
        models: &[String],
        model_settings: &std::collections::BTreeMap<String, settings::ProfileModelSettings>,
    ) -> Result<(), ControlError> {
        let name = name.trim();
        if !valid_profile_name(name) {
            return Err(control_error("invalid profile name"));
        }
        let (config_value, runtime_value) = encode_config_pair(config, runtime)?;
        let name = name.to_owned();
        let models = models.to_vec();
        let model_settings = model_settings.clone();
        self.commit(
            self.lock(),
            |state| settings::save_settings(&self.dir, &self.root, &state.settings),
            |state| {
                let now = timestamp::now_iso8601();
                let created_at = state
                    .settings
                    .profiles
                    .get(&name)
                    .map(|row| row.created_at.clone())
                    .unwrap_or_else(|| now.clone());
                state.settings.profiles.insert(
                    name.clone(),
                    settings::ProfileRow {
                        config: config_value.clone(),
                        runtime: runtime_value.clone(),
                        models: models.clone(),
                        model_settings: model_settings.clone(),
                        created_at,
                        updated_at: now,
                    },
                );
            },
        )
    }

    pub(crate) fn set_profile_models(
        &self,
        name: &str,
        models: &[String],
    ) -> Result<(), ControlError> {
        let name = name.trim();
        if !valid_profile_name(name) {
            return Err(control_error("invalid profile name"));
        }
        let models = models.to_vec();
        let state = self.lock();
        if !state.settings.profiles.contains_key(name) {
            return Err(control_error("model profile not found"));
        }
        let name = name.to_owned();
        self.commit(
            state,
            |state| settings::save_settings(&self.dir, &self.root, &state.settings),
            |state| {
                if let Some(row) = state.settings.profiles.get_mut(&name) {
                    row.models = models.clone();
                    row.updated_at = timestamp::now_iso8601();
                }
            },
        )
    }
}

fn valid_profile_name(name: &str) -> bool {
    !name.trim().is_empty()
        && name.trim() == name
        && name.len() <= 128
        && !is_vendor_slot(name)
        && !name.chars().any(char::is_control)
}

fn fallback_row(
    state: &ControlState,
    removed: &str,
) -> Result<settings::ModelStateRow, ControlError> {
    let remaining = state
        .settings
        .profiles
        .iter()
        .find(|(name, _)| name.as_str() != removed && !is_vendor_slot(name));
    let (config, runtime, active_profile) = if let Some((name, profile)) = remaining {
        decode_config_pair(&profile.config, &profile.runtime)?;
        (
            profile.config.clone(),
            profile.runtime.clone(),
            Some(name.clone()),
        )
    } else {
        let config = ModelConfig::default();
        let credentials = ProviderCredentials::for_protocol(config.protocol);
        let (config, runtime) = encode_config_pair(&config, &credentials)?;
        (config, runtime, None)
    };
    Ok(settings::ModelStateRow {
        config,
        runtime,
        active_profile,
        updated_at: timestamp::now_iso8601(),
    })
}
