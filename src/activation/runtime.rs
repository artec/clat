//! 生产态模型激活执行器与主机级常驻唤醒协调器。

use super::catalog::ActivationTarget;
use super::policy::{ActivationEngine, ActivationPort};
use super::{ACTIVATION_PROMPT, ModelActivationSettings, VendorRuntimeSnapshot};
use crate::model::{
    CancelToken, FinishReason, ModelConfig, ModelItem, ModelOptions, ModelRequest,
    ProviderCredentials,
};
use crate::plugins::services::{MonitorService, ProviderRegistry};
use crate::providers::ProviderAllowance;
use std::collections::HashMap;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const ACTIVATION_DEADLINE: Duration = Duration::from_secs(30);
const ACTIVATION_OUTPUT_LIMIT: u32 = 64;

/// 主机级模型激活协调器：共享运行态快照并提供配置变更/退出即时唤醒。
pub(crate) struct HostActivationCoordinator {
    wake: (Mutex<u64>, Condvar),
    engine: Mutex<ActivationEngine>,
    cancel: Mutex<CancelToken>,
}

impl Default for HostActivationCoordinator {
    fn default() -> Self {
        Self::new()
    }
}

impl HostActivationCoordinator {
    pub(crate) fn new() -> Self {
        Self {
            wake: (Mutex::new(0), Condvar::new()),
            engine: Mutex::new(ActivationEngine::new()),
            cancel: Mutex::new(CancelToken::new()),
        }
    }

    /// 配置变更或关闭时调用，立刻唤醒休眠中的后台线程。
    pub(crate) fn notify(&self) {
        let mut generation = self.wake.0.lock().expect("activation wake lock");
        *generation = generation.wrapping_add(1);
        self.wake.1.notify_all();
    }

    /// 进程退出时调用：取消在途 HTTP 请求并立即唤醒退出循环。
    pub(crate) fn shutdown(&self) {
        self.cancel.lock().expect("activation cancel lock").cancel();
        self.notify();
    }

    pub(crate) fn cancel_token(&self) -> CancelToken {
        self.cancel.lock().expect("activation cancel lock").clone()
    }

    pub(crate) fn current_generation(&self) -> u64 {
        *self.wake.0.lock().expect("activation wake lock")
    }

    /// 等待下一次唤醒或到达 `timeout`。
    pub(crate) fn wait_timeout(&self, seen_generation: u64, timeout: Duration) {
        let guard = self.wake.0.lock().expect("activation wake lock");
        if *guard != seen_generation {
            return;
        }
        let _ = self.wake.1.wait_timeout(guard, timeout);
    }

    pub(crate) fn snapshot(&self, target_id: &str) -> Option<VendorRuntimeSnapshot> {
        self.engine
            .lock()
            .expect("activation engine lock")
            .snapshot(target_id)
    }

    pub(crate) fn reconcile(&self, settings: &ModelActivationSettings) {
        self.engine
            .lock()
            .expect("activation engine lock")
            .reconcile_settings(settings);
    }

    /// 在无 application 锁状态下执行一轮策略评估与网络探针。
    pub(crate) fn tick_with_port(
        &self,
        settings: &ModelActivationSettings,
        port: &dyn ActivationPort,
    ) -> Duration {
        let now_ms = current_unix_ms();
        let tz = jiff::tz::TimeZone::system();
        let mut engine = self.engine.lock().expect("activation engine lock");
        engine.reconcile_settings(settings);
        engine.tick(settings, now_ms, &tz, port)
    }
}

/// 生产态外部端口：复用 CLAT 既有额度通道与 ProviderRegistry 发送极简激活消息。
pub(crate) struct LiveActivationPort<F>
where
    F: Fn(&'static str, bool, &CancelToken) -> ProviderAllowance,
{
    routes: HashMap<String, (ModelConfig, ProviderCredentials, Option<&'static str>)>,
    providers: Arc<ProviderRegistry>,
    monitor: Option<Arc<dyn MonitorService>>,
    console_reader: F,
    cancel: CancelToken,
}

impl<F> LiveActivationPort<F>
where
    F: Fn(&'static str, bool, &CancelToken) -> ProviderAllowance,
{
    pub(crate) fn new(
        targets: Vec<ActivationTarget>,
        providers: Arc<ProviderRegistry>,
        monitor: Option<Arc<dyn MonitorService>>,
        console_reader: F,
        cancel: CancelToken,
    ) -> Self {
        let mut routes = HashMap::new();
        for target in targets {
            if let Some((config, credentials)) = target.route {
                routes.insert(target.id, (config, credentials, target.quota_auth));
            }
        }
        Self {
            routes,
            providers,
            monitor,
            console_reader,
            cancel,
        }
    }
}

impl<F> ActivationPort for LiveActivationPort<F>
where
    F: Fn(&'static str, bool, &CancelToken) -> ProviderAllowance,
{
    fn query_allowance(&self, target_id: &str, force: bool) -> ProviderAllowance {
        let Some((config, credentials, console_auth)) = self.routes.get(target_id) else {
            return ProviderAllowance::state("unavailable");
        };
        if let Some(provider) = console_auth {
            return (self.console_reader)(provider, force, &self.cancel);
        }
        self.monitor.as_ref().map_or_else(
            || ProviderAllowance::state("unavailable"),
            |monitor| monitor.goal_allowance(config, credentials, force),
        )
    }

    fn send_activation(&self, target_id: &str) -> Result<(), String> {
        let Some((config, credentials, _)) = self.routes.get(target_id) else {
            return Err("unconfigured".into());
        };
        send_probe(&self.providers, config, credentials, &self.cancel)
    }
}

/// 向目标厂商发送极简激活请求，不携带 tools、系统提示词或会话历史。
pub(crate) fn send_probe(
    providers: &ProviderRegistry,
    config: &ModelConfig,
    credentials: &ProviderCredentials,
    cancel: &CancelToken,
) -> Result<(), String> {
    let mut model = providers
        .build(config, credentials)
        .map_err(|_| "provider_unavailable".to_owned())?;
    let items = [ModelItem::user_text(ACTIVATION_PROMPT.to_owned())];
    let tools: [crate::tool::ToolDefinition; 0] = [];
    let options = ModelOptions {
        output_limit: Some(ACTIVATION_OUTPUT_LIMIT),
        ..ModelOptions::default()
    };
    let request_cancel = cancel.child_with_deadline(Instant::now() + ACTIVATION_DEADLINE);
    let response = model
        .stream(
            ModelRequest {
                instructions: None,
                items: &items,
                tools: &tools,
                options: &options,
                cancel: &request_cancel,
                session_id: None,
            },
            &mut Vec::new(),
        )
        .map_err(|error| format!("{:?}", error.kind()))?;
    if response.finish_reason == FinishReason::Cancelled {
        return Err("cancelled".into());
    }
    Ok(())
}

fn current_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .map_or(0, |duration| duration.as_millis() as u64)
}
