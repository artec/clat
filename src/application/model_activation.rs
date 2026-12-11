//! 应用层「模型激活」用例：视图投影、配置校验与主机级后台执行快照。

use super::*;
use crate::activation::catalog::{ActivationTarget, discover_targets, known_target_ids};
use crate::activation::runtime::{HostActivationCoordinator, LiveActivationPort};
use crate::activation::{ActivationConfigError, ActivationMode, ModelActivationSettings};
use serde_json::json;
use std::time::Duration;

/// 后台激活线程在无 application 锁状态下执行一轮检测所需的不可变上下文快照。
pub(crate) struct ActivationTickContext {
    settings: ModelActivationSettings,
    targets: Vec<ActivationTarget>,
    providers: Arc<ProviderRegistry>,
    monitor: Option<Arc<dyn MonitorService>>,
    console: console_quota::ConsoleQuota,
    coordinator: Arc<HostActivationCoordinator>,
    generation: u64,
}

impl ActivationTickContext {
    pub(crate) fn coordinator(&self) -> Arc<HostActivationCoordinator> {
        Arc::clone(&self.coordinator)
    }

    pub(crate) fn generation(&self) -> u64 {
        self.generation
    }

    /// 执行本轮无锁评估与网络探针，并返回下一次建议休眠时长。
    pub(crate) fn run(self) -> Duration {
        let cancel = self.coordinator.cancel_token();
        let console = self.console;
        let port = LiveActivationPort::new(
            self.targets,
            self.providers,
            self.monitor,
            move |provider, force, cancel| console.wait_for_allowance(provider, force, cancel),
            cancel,
        );
        self.coordinator.tick_with_port(&self.settings, &port)
    }
}

impl TrustedProjectApplication {
    /// 返回「模型激活」设置页视图：当前策略 + 当前选定入口的五小时限额目标。
    pub fn model_activation_view(&self) -> Result<Value, ApplicationError> {
        let settings = self.control.model_activation();
        let targets = discover_targets(self.config.as_ref(), &self.control);
        let settings = visible_activation_settings(settings, &targets);
        let vendors = targets
            .into_iter()
            .map(|target| {
                let status = self
                    .host_storage
                    .activation
                    .snapshot(&target.id)
                    .unwrap_or_default();
                json!({
                    "id": target.id,
                    "vendor": target.vendor,
                    "entry": target.entry,
                    "model": target.model,
                    "configured": target.configured,
                    "quota_ready": target.quota_ready,
                    "quota_auth": target.quota_auth,
                    "status": status,
                })
            })
            .collect::<Vec<_>>();
        Ok(json!({
            "settings": settings,
            "vendors": vendors,
        }))
    }

    /// 校验并原子保存主机级「模型激活」策略，保存后立即唤醒后台激活循环。
    pub fn save_model_activation(
        &self,
        settings: ModelActivationSettings,
    ) -> Result<(), ApplicationError> {
        let _update = self
            .host_storage
            .model_updates
            .lock()
            .expect("model updates");
        let known = known_target_ids();
        let validated = settings.validate(&known).map_err(config_error)?;
        if validated.mode != ActivationMode::Off {
            let targets = discover_targets(self.config.as_ref(), &self.control);
            let has_unconfigured = validated.vendors.iter().any(|id| {
                !targets
                    .iter()
                    .any(|target| target.id == *id && target.configured)
            });
            if has_unconfigured {
                return Err(ApplicationError::presented(crate::i18n::UiMessage::new(
                    "activation.unconfigured_vendor",
                )));
            }
        }
        self.control
            .set_model_activation(validated.clone())
            .map_err(|error| ApplicationError::new(error.to_string()))?;
        self.host_storage.activation.reconcile(&validated);
        self.host_storage.publish_model_settings();
        Ok(())
    }

    /// 打包一轮后台激活检查所需上下文，调用方应立刻释放 application 锁后再执行 `run()`。
    pub(crate) fn prepare_model_activation_tick(&self) -> ActivationTickContext {
        let generation = self.host_storage.activation.current_generation();
        let settings = self.control.model_activation();
        let targets = if settings.mode == ActivationMode::Off || settings.vendors.is_empty() {
            Vec::new()
        } else {
            discover_targets(self.config.as_ref(), &self.control)
        };
        let settings = visible_activation_settings(settings, &targets);
        ActivationTickContext {
            settings,
            targets,
            providers: Arc::clone(&self.providers),
            monitor: self.monitor.clone(),
            console: self.console_quota(),
            coordinator: Arc::clone(&self.host_storage.activation),
            generation,
        }
    }

    /// 进程退出时终止后台激活线程的在途请求并唤醒循环退出。
    pub(crate) fn shutdown_model_activation(&self) {
        self.host_storage.activation.shutdown();
    }
}

/// 视图和本轮检查只保留当前列出的入口。磁盘上的勾选不改，切回那个入口时还能回来。
fn visible_activation_settings(
    mut settings: ModelActivationSettings,
    targets: &[ActivationTarget],
) -> ModelActivationSettings {
    settings
        .vendors
        .retain(|id| targets.iter().any(|target| target.id == *id));
    settings
}

fn config_error(error: ActivationConfigError) -> ApplicationError {
    let key = match error {
        ActivationConfigError::InvalidInterval => "activation.invalid_interval",
        ActivationConfigError::InvalidVendors => "activation.invalid_vendors",
        ActivationConfigError::EmptyVendors => "activation.empty_vendors",
    };
    ApplicationError::presented(crate::i18n::UiMessage::new(key))
}
