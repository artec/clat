use super::*;

#[test]
fn plugin_shortcuts_require_a_selected_package_and_follow_the_active_tab() {
    let mut tui = crate::tui::snapshot_tests::Harness::trusted("plugin-key-hints", 100, 24);
    tui.app.plugins.dialog = Some(PluginDialog::new());
    let has_action = |app: &App, caption| {
        app.plugin_shortcut_hints()
            .iter()
            .any(|hint| hint.caption == caption)
    };
    assert!(!has_action(&tui.app, "web.uninstall"));
    let package = serde_json::json!({"id": "test-plugin", "name": "Test Plugin"});
    tui.app.plugins.dialog.as_mut().unwrap().installed = vec![package.clone()];
    assert!(has_action(&tui.app, "web.uninstall"));
    let dialog = tui.app.plugins.dialog.as_mut().unwrap();
    dialog.view = View::Market;
    dialog.market = vec![package];
    assert!(!has_action(&tui.app, "web.uninstall"));
    assert!(has_action(&tui.app, "tui.shortcuts_review"));
}
use serde_json::json;

#[test]
fn language_switch_keeps_plugin_ticket_and_secret_form_but_requires_new_consent() {
    let client = crate::host::HostClient::fixture_for_frontend_tests(&std::env::temp_dir());
    let mut dialog = PluginDialog::new();
    dialog.review = Some(client.plugin_review_fixture_for_tests(json!({"review":{"packages":[]}})));
    dialog.view = View::Review;
    dialog.total = 40;
    dialog.reviewed = 40;
    dialog.accepted = true;
    dialog.config.insert_str("private-form-value");
    assert!(dialog.can_commit());
    let mut ui = PluginUi {
        dialog: Some(dialog),
        ..PluginUi::default()
    };
    ui.set_locale(LocaleContext::new(
        clat_core::client_ports::presentation::Locale::Traditional,
    ));
    let dialog = ui.dialog.as_ref().unwrap();
    assert!(dialog.review.is_some());
    assert_eq!(dialog.config.text(), "private-form-value");
    assert!(!dialog.can_commit());
    assert_eq!(dialog.reviewed, 0);
    assert!(!dialog.accepted);
}

#[test]
fn plg6_capability_commit_requires_explicit_approval_and_all_review_pages() {
    let client = crate::host::HostClient::fixture_for_frontend_tests(&std::env::temp_dir());
    let mut dialog = PluginDialog::new();
    dialog.review = Some(client.plugin_review_fixture_for_tests(json!({"review":{"packages":[]}})));
    dialog.view = View::Review;
    dialog.total = 30;
    dialog.reviewed = 30;
    assert!(
        !dialog.can_commit(),
        "Enter must not request activation without consent"
    );
    dialog.accepted = true;
    dialog.reviewed = 10;
    assert!(
        !dialog.can_commit(),
        "unread permissions cannot be approved"
    );
    dialog.reviewed = 30;
    assert!(dialog.can_commit());
    dialog.pending = true;
    assert!(!dialog.can_commit());
}

#[test]
fn plg6_configuration_is_masked_cleared_and_expired_without_history() {
    let mut dialog = PluginDialog::new();
    dialog.view = View::Config;
    dialog
        .config
        .insert_str("{\"plugin.id\":{\"key\":\"private-marker-47\"}}");
    let text = render::plugin_lines(&dialog, 60)
        .into_iter()
        .flat_map(|line| line.spans.into_iter().map(|span| span.content.into_owned()))
        .collect::<String>();
    assert!(!text.contains("private-marker-47"));
    assert!(text.contains("masked"));
    dialog.expires = Some(Instant::now() - Duration::from_secs(1));
    dialog.expire();
    assert!(dialog.config.text().is_empty());
    assert!(!dialog.accepted);
}

#[cfg(feature = "runtime-tests")]
fn shell() -> (App, PathBuf) {
    let (root, project) = crate::test_support::roots("plg6-ui");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::create_dir_all(&project).unwrap();
    let client = crate::host::HostClient::fixture_for_frontend_tests(&root);
    let mut app = App::open_native(Project::new(&project), client).unwrap();
    app.set_native_online_for_snapshot(true);
    (app, root)
}

#[test]
#[cfg(feature = "runtime-tests")]
fn plg6_reopen_rejects_late_review_and_close_leaves_composer_untouched() {
    let (mut app, root) = shell();
    let (tx, _rx) = mpsc::sync_channel(8);
    app.event_sender = Some(tx);
    app.input.insert_str("owner composer text");
    app.plugins.dialog = Some(PluginDialog::new());
    let first = app.plugin_request().unwrap().4;
    app.close_plugin_dialog();
    app.plugins.dialog = Some(PluginDialog::new());
    let second = app.plugin_request().unwrap().4;
    assert_ne!(first, second);
    let client = app.native_plugin_context().unwrap().0;
    let ticket = client.plugin_review_fixture_for_tests(json!({}));
    app.plugin_loaded(0, 0, first, PluginReply::Review(Ok(ticket)));
    assert!(app.plugins.dialog.as_ref().unwrap().review.is_none());
    assert_eq!(app.input.text(), "owner composer text");
    app.plugins
        .dialog
        .as_mut()
        .unwrap()
        .config
        .insert_str("private-config");
    app.close_plugin_dialog();
    assert!(app.plugins.dialog.is_none());
    drop(app);
    crate::test_support::cleanup_tree(&root);
}

#[test]
#[cfg(feature = "runtime-tests")]
fn plg6_review_resize_invalidates_consent_and_all_packages_are_visible() {
    use ratatui::{Terminal, backend::TestBackend};
    let (mut app, root) = shell();
    let ticket = app
        .native_plugin_context()
        .unwrap()
        .0
        .plugin_review_fixture_for_tests(json!({"review":{
            "packages":[{"id":"first","capabilities":{"hostTools":["read_file"]}},
            {"id":"last","capabilities":{"network":{"origins":["https://example.invalid"]}}}]
        }}));
    let mut dialog = PluginDialog::new();
    dialog.review = Some(ticket);
    dialog.view = View::Review;
    app.plugins.dialog = Some(dialog);
    let mut terminal = Terminal::new(TestBackend::new(90, 26)).unwrap();
    terminal
        .draw(|frame| app.draw_plugin_dialog(frame))
        .unwrap();
    let dialog = app.plugins.dialog.as_mut().unwrap();
    dialog.reviewed = dialog.total;
    dialog.accepted = true;
    let mut short = Terminal::new(TestBackend::new(90, 18)).unwrap();
    short.draw(|frame| app.draw_plugin_dialog(frame)).unwrap();
    assert!(!app.plugins.dialog.as_ref().unwrap().accepted);
    app.plugins.dialog.as_mut().unwrap().accepted = true;
    let mut narrow = Terminal::new(TestBackend::new(40, 18)).unwrap();
    narrow.draw(|frame| app.draw_plugin_dialog(frame)).unwrap();
    assert!(!app.plugins.dialog.as_ref().unwrap().accepted);
    assert!(!app.plugins.dialog.as_ref().unwrap().can_commit());
    drop(app);
    crate::test_support::cleanup_tree(&root);
}

#[test]
#[cfg(feature = "runtime-tests")]
fn plg6_config_paste_and_close_never_modify_conversation_input() {
    let (mut app, root) = shell();
    app.input.insert_str("conversation draft");
    let mut dialog = PluginDialog::new();
    dialog.view = View::Config;
    app.plugins.dialog = Some(dialog);
    assert!(app.plugin_paste("{\"id\":{\"key\":\"secret-marker\"}}"));
    assert_eq!(app.input.text(), "conversation draft");
    assert!(app.plugin_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)));
    assert!(
        app.plugins
            .dialog
            .as_ref()
            .unwrap()
            .config
            .text()
            .is_empty()
    );
    assert!(app.plugin_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)));
    app.plugins.dialog.as_mut().unwrap().pending = true;
    assert!(app.plugin_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)));
    assert!(app.plugins.dialog.is_none());
    assert_eq!(app.input.text(), "conversation draft");
    drop(app);
    crate::test_support::cleanup_tree(&root);
}

#[test]
#[cfg(feature = "runtime-tests")]
fn plg6_browse_scrolls_to_last_plugin_and_filters_by_id() {
    let (mut app, root) = shell();
    let mut dialog = PluginDialog::new();
    dialog.installed = (0..60)
        .map(|i| json!({"id":format!("plugin-{i:02}"),"health":"healthy"}))
        .collect();
    dialog.selected = 59;
    let lines = render::browse_viewport_for_tests(&dialog, 60, 12);
    assert!(lines.contains("plugin-59"));
    assert!(!lines.contains("plugin-00"));
    dialog.query.insert_str("plugin-42");
    assert_eq!(dialog.rows().len(), 1);
    assert_eq!(dialog.rows()[0]["id"], "plugin-42");
    app.plugins.dialog = Some(dialog);
    drop(app);
    crate::test_support::cleanup_tree(&root);
}

#[test]
#[cfg(feature = "runtime-tests")]
fn plg6_failed_generation_switch_never_offers_previous_market_packages() {
    let (mut app, root) = shell();
    let mut dialog = PluginDialog::new();
    dialog.view = View::Market;
    dialog.market = vec![json!({"id":"old-generation-package","manifest_version":1})];
    app.plugins.dialog = Some(dialog);
    app.plugin_key(KeyEvent::new(KeyCode::Char('v'), KeyModifiers::NONE));
    let dialog = app.plugins.dialog.as_ref().unwrap();
    assert_eq!(dialog.market_generation, 2);
    assert!(
        dialog.rows().is_empty(),
        "an unavailable v2 index must not offer a v1 row under its heading"
    );
    drop(app);
    crate::test_support::cleanup_tree(&root);
}

#[test]
fn builtin_protection_uses_server_reasons_with_locale_and_legacy_fallback() {
    let mut dialog = PluginDialog::new();
    dialog.view = View::Builtins;
    let reason = UiMessage::new("common.error").arg("detail", "SERVER_REASON_SENTINEL");
    dialog.builtins = vec![
        json!({"id":"test.core","name":"Fixture","summary":"Fixture summary","instances":[{"phase":"active","configurable":false,"required_by":[{"service_id":"test.core","reason_presentation":reason}]}]}),
    ];
    for locale in [
        clat_core::client_ports::presentation::Locale::English,
        clat_core::client_ports::presentation::Locale::Simplified,
        clat_core::client_ports::presentation::Locale::Traditional,
    ] {
        dialog.locale = LocaleContext::new(locale);
        let text = render::plugin_lines(&dialog, 120)
            .iter()
            .map(|l| l.to_string())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(text.contains("SERVER_REASON_SENTINEL"), "{text}");
    }
    dialog.builtins[0]["instances"][0]
        .as_object_mut()
        .unwrap()
        .remove("required_by");
    let text = render::plugin_lines(&dialog, 120)
        .iter()
        .map(|l| l.to_string())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(text.contains(dialog.locale.text("extension.required_contract")));
}

#[test]
fn builtin_draft_preserves_choices_and_revokes_old_host_preview() {
    let mut draft = super::builtin::BuiltinDraft::default();
    let base =
        serde_json::json!({"instance_id":"a","revision":"1","storage_root":"root","disabled":[]});
    draft.receive(base.clone());
    draft.disabled.insert("builtin.skills".into());
    draft.preview = Some(serde_json::json!({"preview_id":"old"}));
    let mut newer = base.clone();
    newer["instance_id"] = serde_json::json!("b");
    draft.receive(newer);
    assert!(draft.dirty());
    assert!(draft.review);
    assert!(draft.preview.is_none());
    assert!(draft.disabled.contains("builtin.skills"));
    draft.discard();
    assert!(!draft.dirty());
    let mut other = base;
    other["storage_root"] = serde_json::json!("another-root");
    draft.receive(other);
    assert!(!draft.dirty());
}

#[test]
#[cfg(feature = "runtime-tests")]
fn builtin_draft_leave_choices_preserve_chat_and_only_discard_on_request() {
    let (mut app, root) = shell();
    app.input.insert_str("retained conversation draft");
    let mut dialog = PluginDialog::new();
    dialog.view = View::Builtins;
    dialog
        .builtin
        .receive(json!({"instance_id":"host","storage_root":"root","revision":"1","disabled":[]}));
    dialog.builtin.disabled.insert("builtin.web".into());
    app.plugins.dialog = Some(dialog);
    let press = |app: &mut App, code| app.plugin_key(KeyEvent::new(code, KeyModifiers::NONE));
    press(&mut app, KeyCode::Esc);
    assert!(app.plugins.dialog.as_ref().unwrap().view == View::BuiltinLeave);
    press(&mut app, KeyCode::Char('b'));
    assert!(app.plugins.dialog.as_ref().unwrap().builtin.dirty());
    press(&mut app, KeyCode::Esc);
    press(&mut app, KeyCode::Char('k'));
    assert!(app.plugins.dialog.is_none());
    assert!(app.plugins.builtin.dirty());
    let mut dialog = PluginDialog::new();
    dialog.view = View::BuiltinLeave;
    dialog.builtin = app.plugins.builtin.clone();
    app.plugins.dialog = Some(dialog);
    press(&mut app, KeyCode::Char('d'));
    assert!(!app.plugins.builtin.dirty());
    assert_eq!(app.input.text(), "retained conversation draft");
    drop(app);
    crate::test_support::cleanup_tree(&root);
}

#[test]
#[cfg(feature = "runtime-tests")]
fn builtin_config_read_error_keeps_inventory_and_draft_but_revokes_writes() {
    let (mut app, root) = shell();
    let mut dialog = PluginDialog::new();
    dialog.request = 42;
    dialog
        .builtin
        .receive(json!({"instance_id":"host","storage_root":"root","revision":"1","disabled":[]}));
    dialog.builtin.disabled.insert("builtin.web".into());
    dialog.builtin.preview = Some(json!({"preview_id":"old"}));
    app.plugins.dialog = Some(dialog);
    let (epoch, selection) = app.native_selection_identity().unwrap();
    app.plugin_loaded(
        epoch,
        selection,
        42,
        PluginReply::List(Ok(json!({
            "installed":[{"id":"external"}],"builtins":[{"id":"builtin.web"}],
            "builtin_configuration_error":"poisoned config fixture"
        }))),
    );
    let dialog = app.plugins.dialog.as_ref().unwrap();
    assert_eq!(dialog.installed.len(), 1);
    assert_eq!(dialog.builtins.len(), 1);
    assert!(dialog.builtin.dirty());
    assert!(!dialog.builtin.available);
    assert!(dialog.builtin.preview.is_none());
    drop(app);
    crate::test_support::cleanup_tree(&root);
}
