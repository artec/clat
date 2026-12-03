//! MiniMax M Plan 双入口（2026-12-03，GLM 入口机制镜像）：cn/io 入口
//! 各自 Key 槽、切换保留 overrides、记忆入口跨模型切换与重启存活、
//! 跨厂商不携带入口端点。

use super::*;

const CN: &str = "https://api.minimax.cn/v1";
const IO: &str = "https://api.minimax.io/v1";

#[test]
fn minimax_entry_switch_keeps_overrides_and_uses_only_the_destination_key() {
    let (storage_root, project_root) = roots("minimax-entry-switch");
    std::fs::create_dir_all(&project_root).unwrap();
    let project = Project::new(&project_root);
    let app = mount(&project, &storage_root, TestBehavior::Success);
    assert_eq!(app.model_settings_view().unwrap().minimax_entry, "cn");

    let mut domestic =
        crate::ProviderCredentials::for_protocol(crate::ModelProtocol::OpenAiCompatible);
    domestic.set_value(0, "domestic-key".into());
    app.control.upsert_vendor_key("MiniMax", &domestic).unwrap();
    app.select_model_preset("minimax-m4", None, None).unwrap();
    let (mut config, credentials) = app.model_state().unwrap();
    assert_eq!(config.endpoint, CN);
    assert_eq!(credentials.value(0), Some("domestic-key"));

    config.overrides.thinking_level = crate::Override::Set(crate::ThinkingLevel::Max);
    app.save_model_state(&config, &credentials).unwrap();
    app.set_model_preset_entry("io", None).unwrap();
    let (config, credentials) = app.model_state().unwrap();
    assert_eq!(config.endpoint, IO);
    assert_eq!(config.thinking_level, Some(crate::ThinkingLevel::Max));
    // 国际槽无 Key → 空凭据（不串国内槽的 Key）。
    assert!(credentials.value(0).is_none_or(|key| key.is_empty()));
    let view = app.model_settings_view().unwrap();
    assert_eq!(view.minimax_entry, "io");
    assert_eq!(view.current.preset.as_deref(), Some("minimax-m4"));

    // GLM 的入口词不适用 MiniMax 预设（每族只认自己的入口词表）。
    assert!(app.set_model_preset_entry("zai", None).is_err());
    app.set_model_preset_entry("io", Some("international-key".into()))
        .unwrap();
    app.set_model_preset_entry("cn", None).unwrap();
    let (config, credentials) = app.model_state().unwrap();
    assert_eq!(config.endpoint, CN);
    assert_eq!(config.thinking_level, Some(crate::ThinkingLevel::Max));
    assert_eq!(credentials.value(0), Some("domestic-key"));
    app.close().unwrap();
    crate::test_support::cleanup_tree(storage_root.parent().unwrap());
}

#[test]
fn minimax_entry_survives_model_changes_and_restart() {
    let (storage_root, project_root) = roots("minimax-entry-restart");
    std::fs::create_dir_all(&project_root).unwrap();
    let project = Project::new(&project_root);
    let app = mount(&project, &storage_root, TestBehavior::Success);
    app.select_model_preset("minimax-m4", Some("international-key".into()), Some("io"))
        .unwrap();
    // 同族换模型携带入口（GLM 同款语义）。
    app.select_model_preset("minimax-m3.1-flash", None, None)
        .unwrap();
    assert_eq!(app.model_state().unwrap().0.endpoint, IO);
    // 入口词只对本族预设有效；其它厂商预设拒绝。
    assert!(
        app.select_model_preset("opencode-minimax-m3", None, Some("io"))
            .is_err()
    );
    // 跨厂商换模型后，入口 RPC 对非双入口预设报错。
    app.select_model_preset("qwen4-max", None, None).unwrap();
    assert!(app.set_model_preset_entry("io", None).is_err());
    app.close().unwrap();

    let reopened = crate::test_support::reopen_after_close(|| {
        mount_result(&project, &storage_root, TestBehavior::Success)
    });
    let view = reopened.model_settings_view().unwrap();
    assert_eq!(view.minimax_entry, "io");
    assert_eq!(view.current.preset.as_deref(), Some("qwen4-max"));
    assert!(
        !serde_json::to_string(&view)
            .unwrap()
            .contains("international-key")
    );
    // 记忆入口对全族预设生效：切回 MiniMax 预设落到国际腿并恢复该槽
    // Key。
    let preset = preset_by_id("minimax-m4").unwrap();
    assert_eq!(reopened.minimax_preset_endpoint(preset), Some(IO));
    reopened.select_model_preset(preset.id, None, None).unwrap();
    let (config, credentials) = reopened.model_state().unwrap();
    assert_eq!(config.endpoint, IO);
    assert_eq!(config.request_path, "/chat/completions");
    assert_eq!(credentials.value(0), Some("international-key"));
    reopened.close().unwrap();
    crate::test_support::cleanup_tree(storage_root.parent().unwrap());
}
