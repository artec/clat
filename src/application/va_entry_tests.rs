//! VA Coding/Agent Plan 双入口（2026-12-05，GLM/MiniMax 入口机制镜像）：
//! coding/agent 两订阅端点各自 Key 槽（官方明示专属 Key 不通用）、切换
//! 保留 overrides、记忆入口跨模型切换与重启存活、跨厂商不携带入口端点。

use super::*;

const CODING: &str = "https://ark.cn-beijing.volces.com/api/coding/v3";
const AGENT: &str = "https://ark.cn-beijing.volces.com/api/plan/v3";

#[test]
fn va_entry_switch_keeps_overrides_and_uses_only_the_destination_key() {
    let (storage_root, project_root) = roots("va-entry-switch");
    std::fs::create_dir_all(&project_root).unwrap();
    let project = Project::new(&project_root);
    let app = mount(&project, &storage_root, TestBehavior::Success);
    assert_eq!(app.model_settings_view().unwrap().va_entry, "coding");

    let mut coding =
        crate::ProviderCredentials::for_protocol(crate::ModelProtocol::OpenAiCompatible);
    coding.set_value(0, "coding-plan-key".into());
    app.control
        .upsert_vendor_key("Volcengine", &coding)
        .unwrap();
    app.select_model_preset("va-doubao-seed-2.1-pro", None, None)
        .unwrap();
    let (mut config, credentials) = app.model_state().unwrap();
    assert_eq!(config.endpoint, CODING);
    assert_eq!(credentials.value(0), Some("coding-plan-key"));

    config.overrides.thinking_level = crate::Override::Set(crate::ThinkingLevel::Max);
    app.save_model_state(&config, &credentials).unwrap();
    app.set_model_preset_entry("agent", None).unwrap();
    let (config, credentials) = app.model_state().unwrap();
    assert_eq!(config.endpoint, AGENT);
    assert_eq!(config.thinking_level, Some(crate::ThinkingLevel::Max));
    // Agent 槽无 Key → 空凭据（不串 Coding 槽的 Key）。
    assert!(credentials.value(0).is_none_or(|key| key.is_empty()));
    let view = app.model_settings_view().unwrap();
    assert_eq!(view.va_entry, "agent");
    assert_eq!(
        view.current.preset.as_deref(),
        Some("va-doubao-seed-2.1-pro")
    );

    // 其它族的入口词不适用 VA 预设（每族只认自己的入口词表）。
    assert!(app.set_model_preset_entry("zai", None).is_err());
    assert!(app.set_model_preset_entry("io", None).is_err());
    app.set_model_preset_entry("agent", Some("agent-plan-key".into()))
        .unwrap();
    app.set_model_preset_entry("coding", None).unwrap();
    let (config, credentials) = app.model_state().unwrap();
    assert_eq!(config.endpoint, CODING);
    assert_eq!(config.thinking_level, Some(crate::ThinkingLevel::Max));
    assert_eq!(credentials.value(0), Some("coding-plan-key"));
    app.close().unwrap();
    crate::test_support::cleanup_tree(storage_root.parent().unwrap());
}

#[test]
fn va_entry_survives_model_changes_and_restart() {
    let (storage_root, project_root) = roots("va-entry-restart");
    std::fs::create_dir_all(&project_root).unwrap();
    let project = Project::new(&project_root);
    let app = mount(&project, &storage_root, TestBehavior::Success);
    app.select_model_preset(
        "va-doubao-seed-2.1-pro",
        Some("agent-plan-key".into()),
        Some("agent"),
    )
    .unwrap();
    // 同族换模型携带入口（GLM/MiniMax 同款语义）。
    app.select_model_preset("va-kimi-k3.1-pro", None, None)
        .unwrap();
    assert_eq!(app.model_state().unwrap().0.endpoint, AGENT);
    // 入口词只对本族预设有效；其它厂商预设拒绝。
    assert!(
        app.select_model_preset("minimax-m4", None, Some("agent"))
            .is_err()
    );
    // 跨厂商换模型后，入口 RPC 对非双入口预设报错。
    app.select_model_preset("qwen4-max", None, None).unwrap();
    assert!(app.set_model_preset_entry("agent", None).is_err());
    app.close().unwrap();

    let reopened = crate::test_support::reopen_after_close(|| {
        mount_result(&project, &storage_root, TestBehavior::Success)
    });
    let view = reopened.model_settings_view().unwrap();
    assert_eq!(view.va_entry, "agent");
    assert_eq!(view.current.preset.as_deref(), Some("qwen4-max"));
    assert!(
        !serde_json::to_string(&view)
            .unwrap()
            .contains("agent-plan-key")
    );
    // 记忆入口对全族预设生效：切回 VA 预设落到 Agent 腿并恢复该槽 Key。
    let preset = preset_by_id("va-doubao-seed-2.1-pro").unwrap();
    assert_eq!(reopened.va_preset_endpoint(preset), Some(AGENT));
    reopened.select_model_preset(preset.id, None, None).unwrap();
    let (config, credentials) = reopened.model_state().unwrap();
    assert_eq!(config.endpoint, AGENT);
    assert_eq!(config.request_path, "/chat/completions");
    assert_eq!(credentials.value(0), Some("agent-plan-key"));
    reopened.close().unwrap();
    crate::test_support::cleanup_tree(storage_root.parent().unwrap());
}
