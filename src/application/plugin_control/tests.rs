use super::*;
use crate::application::host_tests::fixture;
use crate::plugin::InstallKind;
use crate::{BootstrapApplication, ProjectAuthorization};
use sha2::{Digest as _, Sha256};
use std::path::Path;
use std::sync::Arc;

pub(super) fn install_fixture(root: &Path, host: &HostApplication) -> String {
    let package = root.join("plg2-package");
    std::fs::create_dir_all(&package).unwrap();
    let wasm = include_bytes!("../../../tests/fixtures/wasm/greeter.wasm");
    std::fs::write(package.join("plugin.wasm"), wasm).unwrap();
    std::fs::write(package.join("clat-plugin.json"), serde_json::to_vec(&json!({
        "manifestVersion": 1, "id": "dev.clat.plg2", "name": "PLG-2 greeter", "version": "1.0.0",
        "runtime": {"kind": "wasm-component", "entry": "plugin.wasm", "sha256": format!("{:x}", Sha256::digest(wasm))},
        "capabilities": {"tools": true, "prompts": true},
        "prompts": [{"name": "plg2", "system": "PLG-2 offline system instructions."}],
        "configSchema": {"type": "object", "properties": {"credential": {"type": "string", "writeOnly": true}}}
    })).unwrap()).unwrap();
    let mut store = host.plugin_store().unwrap();
    store
        .install(
            &package,
            Some(json!({"credential":"private-configuration-value", "greeting":"Hello"})),
            true,
            InstallKind::Install,
        )
        .unwrap();
    store.set_enabled("dev.clat.plg2", false).unwrap();
    "dev.clat.plg2".into()
}

fn ticket(host: &mut HostApplication, id: &str, action: &str) -> String {
    host.plugin_prepare(id, action).unwrap()["ticket"]
        .as_str()
        .unwrap()
        .to_owned()
}

#[test]
fn builtin_inventory_tracks_real_project_mounts_and_owned_contributions() {
    let (root, mut host, first, second) = fixture("builtin-inventory");
    host.authorize_and_attach(second.clone(), ProjectAuthorization::grant())
        .unwrap();
    let inventory = host.plugin_list().unwrap();
    let rows = inventory["builtins"]
        .as_array()
        .expect("built-in inventory");
    for row in rows
        .iter()
        .filter(|row| row["id"].as_str().unwrap().starts_with("builtin."))
    {
        for field in ["name_presentation", "summary_presentation"] {
            let key = row[field]["key"].as_str().expect("translation descriptor");
            assert!(
                key.starts_with("extension.builtin."),
                "missing built-in metadata: {}",
                row["id"]
            );
            for locale in [
                crate::i18n::Locale::English,
                crate::i18n::Locale::Simplified,
                crate::i18n::Locale::Traditional,
            ] {
                let catalog: Value = serde_json::from_str(locale.catalog_json()).unwrap();
                assert!(
                    catalog[key].is_string(),
                    "missing localized descriptor: {key}"
                );
            }
        }
    }
    for id in [
        "builtin.development",
        "builtin.draft_images",
        "builtin.goal",
    ] {
        let row = rows.iter().find(|row| row["id"] == id).expect(id);
        assert_eq!(row["runtime"], "rust-builtin");
        assert_eq!(row["instances"].as_array().unwrap().len(), 2);
        assert_eq!(row["management"], "bundled");
        for instance in row["instances"].as_array().unwrap() {
            assert_eq!(instance["phase"], "active");
        }
    }
    let goal = rows.iter().find(|row| row["id"] == "builtin.goal").unwrap();
    assert!(
        goal["instances"][0]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v == "update_goal")
    );
    assert!(
        goal["instances"][0]["commands"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v == "goal")
    );
    assert!(
        goal["instances"][0]["requires"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v == "core.sessions")
    );
    assert!(inventory["installed"].as_array().unwrap().is_empty());
    for action in ["enable", "configure", "rollback", "install", "update"] {
        let error = host.plugin_prepare("builtin.goal", action).unwrap_err();
        assert_eq!(error.presentation().key, "extension.read_only");
    }
    assert!(host.plugin_remove("builtin.goal", false).is_err());
    assert!(host.plugin_remove("builtin.goal", true).is_err());
    assert!(
        host.unmount_idle(&second.root().canonicalize().unwrap())
            .unwrap()
    );
    let inventory = host.plugin_list().unwrap();
    for row in inventory["builtins"].as_array().unwrap() {
        assert_eq!(row["instances"].as_array().unwrap().len(), 1);
        assert_eq!(
            row["instances"][0]["project"],
            first
                .root()
                .canonicalize()
                .unwrap()
                .to_string_lossy()
                .as_ref()
        );
    }
    host.close().unwrap();
    assert!(
        host.plugin_list().unwrap()["builtins"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    crate::test_support::cleanup_tree(&root);
}

#[test]
fn bundled_services_close_even_when_clients_keep_handles_and_uploads() {
    use std::io::Write as _;
    let (root, mut host, first, _) = fixture("builtin-services-close");
    let app = host.attach(first).unwrap();
    let (development, drafts) = {
        let app = app.lock().unwrap();
        (app.development().unwrap(), app.draft_image_store().unwrap())
    };
    let mut png = Vec::new();
    image::DynamicImage::ImageRgba8(image::RgbaImage::new(2, 2))
        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .unwrap();
    let staged = drafts.stage_png(&png).unwrap();
    let target = crate::message::DraftTarget::PendingSession {
        nonce: "close".into(),
    };
    let scope = drafts.open_scope("close", 1, 1, target.clone()).unwrap();
    let mut upload = drafts
        .begin_upload(
            &scope.draft_scope_id,
            1,
            1,
            png.len() as u64,
            "image/png",
            None,
        )
        .unwrap();
    upload.write_all(&png).unwrap();
    drop(app);
    host.close().unwrap();
    assert!(
        !staged.exists(),
        "plugin close reclaims staged sources before final Arc drop"
    );
    assert!(drafts.stage_png(&png).is_err());
    assert!(drafts.open_scope("late", 1, 1, target).is_err());
    assert!(
        drafts
            .begin_upload(
                &scope.draft_scope_id,
                1,
                1,
                png.len() as u64,
                "image/png",
                None
            )
            .is_err()
    );
    assert!(
        upload.finish().is_err(),
        "late uploads cannot publish after close"
    );
    assert_eq!(
        development
            .request("editor.list", json!({}), None)
            .unwrap_err(),
        "host_closed"
    );
    drop(drafts);
    drop(development);
    crate::test_support::cleanup_tree(&root);
}

#[test]
fn plugin_review_is_required_single_use_and_config_never_appears_in_views() {
    let (root, mut host, first, _) = fixture("plugin-review");
    let id = install_fixture(&root, &host);
    let app = host.attach(first).unwrap();
    let review = host.plugin_prepare(&id, "enable").unwrap();
    assert!(!review.to_string().contains("private-configuration-value"));
    assert!(
        !host
            .plugin_list()
            .unwrap()
            .to_string()
            .contains("private-configuration-value")
    );
    let ticket = review["ticket"].as_str().unwrap();
    assert!(host.plugin_commit(ticket, false, BTreeMap::new()).is_err());
    assert_eq!(
        host.plugin_list().unwrap()["installed"][0]["enabled"],
        false
    );
    host.plugin_commit(ticket, true, BTreeMap::new()).unwrap();
    assert!(host.plugin_commit(ticket, true, BTreeMap::new()).is_err());
    assert_eq!(host.plugin_list().unwrap()["installed"][0]["enabled"], true);
    assert!(
        app.lock()
            .unwrap()
            .prompts
            .snapshot()
            .system
            .contains("PLG-2 offline")
    );
    drop(app);
    host.close().unwrap();
    crate::test_support::cleanup_tree(&root);
}

#[test]
fn plugin_reload_reopens_frozen_contributions_in_every_project_and_uninstalls_offline() {
    let (root, mut host, first, second) = fixture("plugin-reload");
    let id = install_fixture(&root, &host);
    let first = host.attach(first).unwrap();
    let second = host
        .authorize_and_attach(second, super::super::ProjectAuthorization::grant())
        .unwrap();
    for app in [&first, &second] {
        let app = app.lock().unwrap();
        app.tools.freeze().unwrap();
        app.prompts.freeze();
    }
    let review = ticket(&mut host, &id, "enable");
    host.plugin_commit(&review, true, BTreeMap::new()).unwrap();
    for app in [&first, &second] {
        let app = app.lock().unwrap();
        assert!(app.prompts.snapshot().system.contains("PLG-2 offline"));
        let tool = app
            .tools
            .definitions()
            .into_iter()
            .find(|t| t.name.contains("plg2"))
            .expect("new tools after freeze");
        let output = app
            .tools
            .get(&tool.name)
            .unwrap()
            .invoke(
                &json!({"name":"Local"}),
                app.project(),
                &crate::CancelToken::new(),
            )
            .unwrap();
        assert!(!output.is_null(), "offline installed plugin must execute");
    }
    let scoped = first
        .lock()
        .unwrap()
        .prepare_session_mount(None)
        .unwrap()
        .mount()
        .unwrap();
    let check_scoped = || {
        assert!(!scoped.prompts.snapshot().system.contains("PLG-2 offline"));
        assert!(
            scoped
                .tools
                .definitions()
                .iter()
                .all(|tool| !tool.name.contains("plg2"))
        );
    };
    check_scoped();
    host.plugin_remove(&id, true).unwrap();
    check_scoped();
    scoped.close().unwrap();
    assert!(
        host.plugin_list().unwrap()["installed"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert!(
        !host
            .storage_root()
            .join("plugin-store/artifacts")
            .join(&id)
            .exists()
    );
    for app in [&first, &second] {
        let app = app.lock().unwrap();
        assert!(!app.prompts.snapshot().system.contains("PLG-2 offline"));
        assert!(
            app.tools
                .definitions()
                .iter()
                .all(|t| !t.name.contains("plg2"))
        );
    }
    drop(first);
    drop(second);
    host.close().unwrap();
    crate::test_support::cleanup_tree(&root);
}

#[test]
fn plugin_review_rejects_registry_changes_and_cancel_or_expiry() {
    let (root, mut host, _, _) = fixture("plugin-stale-review");
    let id = install_fixture(&root, &host);
    let stale = ticket(&mut host, &id, "enable");
    host.plugin_store()
        .unwrap()
        .configure(&id, json!({"credential":"replacement-secret"}))
        .unwrap();
    assert!(
        host.plugin_commit(&stale, true, BTreeMap::new())
            .unwrap_err()
            .to_string()
            .contains("changed")
    );
    let cancelled = ticket(&mut host, &id, "enable");
    host.plugin_cancel(&cancelled);
    assert!(
        host.plugin_commit(&cancelled, true, BTreeMap::new())
            .is_err()
    );
    let expired = ticket(&mut host, &id, "enable");
    host.plugin_reviews.get_mut(&expired).unwrap().started =
        Instant::now() - Duration::from_secs(901);
    assert!(host.plugin_commit(&expired, true, BTreeMap::new()).is_err());
    assert_eq!(
        host.plugin_list().unwrap()["installed"][0]["enabled"],
        false
    );
    host.close().unwrap();
    crate::test_support::cleanup_tree(&root);
}

#[test]
fn plugin_configuration_is_private_and_errors_do_not_echo_submitted_values() {
    let (root, mut host, _, _) = fixture("plugin-config");
    let id = install_fixture(&root, &host);
    let review = ticket(&mut host, &id, "configure");
    let secret = "unique-secret-never-in-events";
    let result = host
        .plugin_commit(
            &review,
            true,
            BTreeMap::from([(id.clone(), json!({"credential":secret}))]),
        )
        .unwrap();
    assert!(!result.to_string().contains(secret));
    assert!(!host.plugin_list().unwrap().to_string().contains(secret));
    let registry = host.storage_root().join("plugin-store/registry.json");
    assert!(std::fs::read_to_string(&registry).unwrap().contains(secret));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        assert_eq!(
            std::fs::metadata(registry).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
    host.close().unwrap();
    crate::test_support::cleanup_tree(&root);
}

#[test]
fn plugin_mutation_refuses_a_run_in_any_project_without_changing_registry_or_tools() {
    let (root, mut host, first, second) = crate::application::host_tests::fixture_with_behavior(
        "plugin-busy",
        crate::test_support::TestBehavior::TimedDeltas {
            count: 200,
            interval_ms: 20,
        },
    );
    let id = install_fixture(&root, &host);
    let first = host.attach(first).unwrap();
    let second = host
        .authorize_and_attach(second, super::super::ProjectAuthorization::grant())
        .unwrap();
    let review = ticket(&mut host, &id, "enable");
    host.plugin_commit(&review, true, BTreeMap::new()).unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    let handle = {
        let mut app = first.lock().unwrap();
        crate::test_support::configure_test_model(&app);
        app.start_run(crate::ApplicationRunRequest {
            message: crate::message::PendingMessage::text("keep running"),
            approver: std::sync::Arc::new(allow_plugin_test),
            asker: None,
            events: Box::new(crate::test_support::SharedEvents(std::sync::Arc::new(
                std::sync::Mutex::new(Vec::new()),
            ))),
            completion: tx,
        })
        .unwrap()
    };
    assert!(!handle.is_finished());
    assert!(
        host.plugin_prepare(&id, "enable")
            .unwrap_err()
            .to_string()
            .contains("finish active runs")
    );
    assert!(host.plugin_remove(&id, true).is_err());
    assert_eq!(host.plugin_list().unwrap()["installed"][0]["enabled"], true);
    assert!(
        second
            .lock()
            .unwrap()
            .prompts
            .snapshot()
            .system
            .contains("PLG-2 offline")
    );
    handle.cancel();
    handle.join().unwrap();
    rx.recv_timeout(crate::test_support::HANG).unwrap().unwrap();
    drop(first);
    drop(second);
    host.close().unwrap();
    crate::test_support::cleanup_tree(&root);
}

fn allow_plugin_test(
    _: crate::PermissionRequest,
    _: &crate::CancelToken,
) -> crate::PermissionDecision {
    crate::PermissionDecision::Allow
}

#[test]
fn host_reopen_cleans_interrupted_downloads_without_deleting_installed_state() {
    let (root, mut host, first, _) = fixture("plugin-interrupted-download");
    let id = install_fixture(&root, &host);
    let abandoned = host.storage_root().join("plugin-market-staging/abandoned");
    std::fs::create_dir_all(&abandoned).unwrap();
    std::fs::write(abandoned.join("partial.clatpkg"), "interrupted download").unwrap();
    host.close().unwrap();
    drop(host);
    let app = super::super::BootstrapApplication::open(first, root.join("state"))
        .unwrap()
        .authorize_and_mount(super::super::ProjectAuthorization::grant())
        .unwrap();
    let mut reopened = HostApplication::new(app);
    assert!(
        !abandoned.exists(),
        "unreviewed downloads are inert and recoverable garbage"
    );
    assert_eq!(reopened.plugin_list().unwrap()["installed"][0]["id"], id);
    assert_eq!(
        reopened.plugin_store().unwrap().configuration(&id).unwrap()["credential"],
        "private-configuration-value"
    );
    reopened.close().unwrap();
    drop(reopened);
    crate::test_support::cleanup_tree(&root);
}

#[test]
fn plg6_caller_ticket_is_unique_and_legacy_prepare_still_works() {
    let (root, mut host, _, _) = fixture("plg6-ticket");
    let id = install_fixture(&root, &host);
    let chosen = uuid::Uuid::new_v4().to_string();
    let review = host
        .plugin_prepare_ticket(&id, "enable", 1, Some(&chosen))
        .unwrap();
    assert_eq!(review["ticket"], chosen);
    assert!(
        host.plugin_prepare_ticket(&id, "enable", 1, Some(&chosen))
            .is_err()
    );
    assert!(
        host.plugin_prepare_ticket(&id, "enable", 1, Some("invalid"))
            .is_err()
    );
    assert!(host.plugin_reviews.contains_key(&chosen));
    host.plugin_cancel(&chosen);
    assert!(!host.plugin_reviews.contains_key(&chosen));
    let legacy = ticket(&mut host, &id, "enable");
    host.plugin_cancel(&legacy);
    host.close().unwrap();
    crate::test_support::cleanup_tree(&root);
}

#[test]
fn static_configuration_survives_settings_writes_and_reopen_without_mounting_disabled_features() {
    use crate::test_support::{TestBehavior, TestProviderPlugin};
    let (root, mut host, first, second) = fixture("static-composition");
    let inventory = host.plugin_list().unwrap();
    let disabled: Vec<_> = inventory["builtins"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|row| {
            row["id"].as_str().unwrap().starts_with("builtin.")
                && row["instances"][0]["configurable"] == true
        })
        .map(|row| row["id"].as_str().unwrap().to_owned())
        .collect();
    let absent_tools: Vec<String> = inventory["builtins"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|row| disabled.contains(&row["id"].as_str().unwrap().to_owned()))
        .flat_map(|row| {
            row["instances"][0]["tools"]
                .as_array()
                .unwrap()
                .iter()
                .map(|tool| tool.as_str().unwrap().to_owned())
        })
        .collect();
    assert!(disabled.contains(&"builtin.compaction".into()));
    assert!(disabled.contains(&"builtin.todo".into()));
    assert!(disabled.contains(&"builtin.wasm_adapter".into()));
    for id in [
        "builtin.web",
        "builtin.history",
        "builtin.provider_monitor",
        "builtin.language_intelligence",
    ] {
        assert!(
            disabled.contains(&id.into()),
            "feature port must allow absence: {id}"
        );
    }
    host.close().unwrap();
    drop(host);
    let settings = root.join("state/builtin-plugins.json");
    let value = json!({"unit":{"name":"builtin-plugins","version":1},"disabled":disabled});
    std::fs::write(&settings, serde_json::to_vec(&value).unwrap()).unwrap();
    for _ in 0..2 {
        let app = BootstrapApplication::open(first.clone(), root.join("state"))
            .unwrap()
            .authorize_and_mount_with_provider(Arc::new(TestProviderPlugin {
                behavior: TestBehavior::Success,
            }))
            .unwrap();
        let mut host = HostApplication::new(app);
        let project = host.attach(first.clone()).unwrap();
        {
            let mut app = project.lock().unwrap();
            assert!(app.compactor.is_none());
            assert!(app.todo.is_none());
            assert!(app.titler.is_none());
            assert!(app.monitor.is_none());
            assert!(app.history.is_none());
            assert!(app.web.is_none());
            assert_eq!(
                app.web_settings().unwrap_err().presentation().key,
                "extension.disabled_builtin"
            );
            let (changes, updates) = std::sync::mpsc::channel();
            app.subscribe(changes);
            app.composition.stop_external_plugins().unwrap();
            app.reload_external_plugins().unwrap();
            let config = crate::ModelConfig {
                model: "test".into(),
                endpoint: "https://example.invalid/v1".into(),
                ..Default::default()
            };
            let keys = crate::ProviderCredentials::for_protocol(config.protocol);
            app.save_model_state(&config, &keys).unwrap();
            assert!(
                updates
                    .try_iter()
                    .any(|event| matches!(event, crate::ApplicationEvent::ModelsUpdated)),
                "model notifications must not depend on optional quota monitoring"
            );
        }
        // A later disk edit is not online authority, even for a newly attached project.
        std::fs::write(&settings, b"{").unwrap();
        let attached = host
            .authorize_and_attach(second.clone(), ProjectAuthorization::grant())
            .unwrap();
        drop(attached);
        let inventory = host.plugin_list().unwrap();
        std::fs::write(&settings, serde_json::to_vec(&value).unwrap()).unwrap();
        for id in &disabled {
            let row = inventory["builtins"]
                .as_array()
                .unwrap()
                .iter()
                .find(|row| row["id"] == *id)
                .unwrap();
            assert_eq!(row["instances"][0]["phase"], "disabled", "{id}");
            assert!(
                row["instances"][0]["tools"].as_array().unwrap().is_empty(),
                "{id}"
            );
            assert!(
                row["instances"][0]["commands"]
                    .as_array()
                    .unwrap()
                    .is_empty(),
                "{id}"
            );
        }
        let (completion, received) = std::sync::mpsc::channel();
        let run = project
            .lock()
            .unwrap()
            .start_run(crate::ApplicationRunRequest {
                message: crate::message::PendingMessage::text("still runs"),
                approver: Arc::new(allow_plugin_test),
                asker: None,
                events: Box::new(crate::test_support::SharedEvents(Arc::new(
                    std::sync::Mutex::new(Vec::new()),
                ))),
                completion,
            })
            .unwrap();
        run.join().unwrap();
        assert!(
            received
                .recv_timeout(crate::test_support::HANG)
                .unwrap()
                .is_ok()
        );
        {
            let mut app = project.lock().unwrap();
            let original = app.current_session_id().unwrap();
            app.new_session().unwrap();
            let target = crate::application::target_services::TargetServices::new(
                &app,
                &original,
                Arc::new(crate::web_tools::PaidCallBudget::new(0)),
                Arc::new(std::sync::atomic::AtomicU64::new(u64::MAX)),
            )
            .expect("automatic targets must tolerate disabled feature tools");
            for tool in &absent_tools {
                assert!(
                    target.runtime.tools.get(tool).is_none(),
                    "disabled tool was resurrected in target: {tool}"
                );
            }
            target.close().unwrap();
        }
        drop(project);
        host.close().unwrap();
        drop(host);
        let saved: Value = serde_json::from_slice(&std::fs::read(&settings).unwrap()).unwrap();
        assert_eq!(saved, value, "model settings writers preserve composition");
    }
    for (id, key) in [
        ("builtin.default_permission", "extension.required_builtin"),
        ("builtin.typo", "extension.unknown_builtin"),
    ] {
        let config = json!({"unit":{"name":"builtin-plugins","version":1},"disabled":[id]});
        std::fs::write(&settings, serde_json::to_vec(&config).unwrap()).unwrap();
        let error = BootstrapApplication::open(first.clone(), root.join("state"))
            .unwrap()
            .authorize_and_mount_with_provider(Arc::new(TestProviderPlugin {
                behavior: TestBehavior::Success,
            }))
            .err()
            .expect("invalid composition must refuse startup");
        assert_eq!(error.presentation().key, key);
    }
    crate::test_support::cleanup_tree(&root);
}

#[test]
fn builtin_config_save_does_not_change_external_reload_composition() {
    let (root, mut host, first, _) = fixture("builtin-config-reload");
    let app = host.attach(first).unwrap();
    let id = install_fixture(&root, &host);
    let base = host.builtin_plugins_get().unwrap();
    let mut edit = json!({"instance_id":base["instance_id"],"revision":base["revision"],
        "disabled":["builtin.skills","builtin.mcp_adapter"]});
    edit["preview_id"] = host.builtin_plugins_preview(edit.clone()).unwrap()["preview_id"].clone();
    host.builtin_plugins_set(edit).unwrap();
    let review = ticket(&mut host, &id, "enable");
    host.plugin_commit(&review, true, BTreeMap::new()).unwrap();
    assert!(app.lock().unwrap().builtin_availability()["builtin.skills"].enabled);
    assert!(app.lock().unwrap().builtin_availability()["builtin.mcp_adapter"].enabled);
    assert_eq!(
        host.builtin_plugins_get().unwrap()["current"],
        base["current"]
    );
    drop(app);
    host.close().unwrap();
    drop(host);
    crate::test_support::cleanup_tree(&root);
}
