use crate::app::Desktop;
use clat_core::client_ports::{host::HostClient, presentation::UiMessage};
use serde_json::Value;
use std::{sync::atomic::Ordering, time::Duration};
use tauri::{ExitRequestApi, Manager};
use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogKind};

pub fn request(app: &tauri::AppHandle) -> Result<(), UiMessage> {
    let state = app.state::<Desktop>();
    if state
        .updates
        .lock()
        .map_err(|_| UiMessage::new("desktop.update_state_unavailable"))?
        .phase
        == crate::update::Phase::Installing
    {
        return Err(UiMessage::new("update.cannot_cancel"));
    }
    if state.quitting.load(Ordering::Acquire) || state.quit_pending.swap(true, Ordering::AcqRel) {
        return Ok(());
    }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let status = host_status(&app).await;
        let confirmed = confirm_if_needed(status, |prompt| confirm(&app, prompt)).await;
        finish(&app, confirmed).await;
    });
    Ok(())
}

async fn host_status(app: &tauri::AppHandle) -> Result<Option<Value>, String> {
    if crate::app::smoke_mode() {
        return Ok(None);
    }
    let host = app
        .state::<Desktop>()
        .host
        .lock()
        .map_err(|e| e.to_string())?
        .clone();
    let worker = tauri::async_runtime::spawn_blocking(move || {
        if let Some(host) = host
            && let Ok(status) = host.runtime_status()
        {
            return Ok(Some(status));
        }
        HostClient::local_runtime_status()
    });
    tokio::time::timeout(Duration::from_secs(3), worker)
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())?
}

enum QuitPrompt {
    Busy(Value),
    Unknown,
}

async fn confirm_if_needed<F: Future<Output = bool>>(
    status: Result<Option<Value>, String>,
    ask: impl FnOnce(QuitPrompt) -> F,
) -> bool {
    let prompt = match status {
        Ok(None) => return true,
        Ok(Some(value)) if value["ready"] == true => return true,
        Ok(Some(value)) if value["ready"] == false => QuitPrompt::Busy(value),
        _ => QuitPrompt::Unknown,
    };
    ask(prompt).await
}

async fn confirm(app: &tauri::AppHandle, prompt: QuitPrompt) -> bool {
    crate::app::show(app);
    let l = crate::localization::context(app);
    let message = quit_confirmation_text(l, &prompt);
    let title = l.text("desktop.quit");
    let mut dialog = app
        .dialog()
        .message(message)
        .title(title)
        .kind(MessageDialogKind::Warning)
        .buttons(MessageDialogButtons::OkCancelCustom(
            title.into(),
            l.text("common.cancel").into(),
        ));
    if let Some(window) = app.get_webview_window("main") {
        dialog = dialog.parent(&window);
    }
    let (decision, response) = tokio::sync::oneshot::channel();
    dialog.show(move |confirmed| {
        let _ = decision.send(confirmed);
    });
    response.await.unwrap_or(false)
}

fn quit_confirmation_text(
    locale: clat_core::client_ports::presentation::LocaleContext,
    prompt: &QuitPrompt,
) -> String {
    match prompt {
        QuitPrompt::Busy(value) => crate::quit_notice::notice(locale, value, true),
        QuitPrompt::Unknown => locale.text("desktop.quit_status_unavailable").to_string(),
    }
}

fn quit_stops_host_after_confirm(confirmed: bool) -> bool {
    confirmed
}

async fn finish(app: &tauri::AppHandle, confirmed: bool) {
    if quit_stops_host_after_confirm(confirmed) {
        match stop_host_for_quit(app).await {
            Ok(()) if prepare_exit(app).is_ok() => app.exit(0),
            Ok(()) => {}
            Err(error) => {
                let locale = crate::localization::context(app);
                let _ = app
                    .dialog()
                    .message(locale.render(&error))
                    .title(locale.text("desktop.quit"))
                    .kind(MessageDialogKind::Error)
                    .blocking_show();
            }
        }
    }
    app.state::<Desktop>()
        .quit_pending
        .store(false, Ordering::Release);
}

async fn stop_host_for_quit(app: &tauri::AppHandle) -> Result<(), UiMessage> {
    if crate::app::smoke_mode() {
        return Ok(());
    }
    let app = app.clone();
    tauri::async_runtime::spawn_blocking(move || stop_host_for_quit_blocking(&app))
        .await
        .map_err(|_| UiMessage::new("desktop.stop_worker_failed"))?
}

fn stop_host_for_quit_blocking(app: &tauri::AppHandle) -> Result<(), UiMessage> {
    let state = app.state::<Desktop>();
    let _connection = state
        .connection
        .lock()
        .map_err(|_| UiMessage::new("desktop.state_unavailable"))?;
    state.startup.cancel();
    if let Some(backend) = state.backend.as_ref() {
        if let Err(error) = backend.stop_host()
            && host_still_running()
        {
            return Err(UiMessage::new("desktop.tray_stop_failed").arg("reason", error));
        }
    } else if let Some((client, _)) = HostClient::local_runtime_observation()
        .map_err(|error| UiMessage::new("desktop.tray_stop_failed").arg("reason", error))?
    {
        client
            .stop_host()
            .map_err(|error| UiMessage::new("desktop.tray_stop_failed").arg("reason", error))?;
    }
    state
        .host
        .lock()
        .map_err(|_| UiMessage::new("desktop.state_unavailable"))?
        .take();
    Ok(())
}

fn host_still_running() -> bool {
    HostClient::local_runtime_observation()
        .ok()
        .flatten()
        .is_some()
}

/// Commit desktop exit without repeating the Host check after a menu quit.
/// Native exit still runs the same installer guard and cleanup path.
pub(super) fn prepare_exit(app: &tauri::AppHandle) -> Result<(), UiMessage> {
    let state = app.state::<Desktop>();
    let updates = state
        .updates
        .lock()
        .map_err(|_| UiMessage::new("desktop.update_state_unavailable"))?;
    if !updates.allow_exit(false) {
        return Err(UiMessage::new("update.cannot_cancel"));
    }
    state.quitting.store(true, Ordering::Release);
    Ok(())
}

pub fn on_exit_requested(app: &tauri::AppHandle, code: Option<i32>, api: ExitRequestApi) {
    let state = app.state::<Desktop>();
    let restart = code == Some(tauri::RESTART_EXIT_CODE);
    if !restart && !state.quitting.load(Ordering::Acquire) {
        api.prevent_exit();
        let _ = request(app);
    } else if !state.updates.lock().expect("updates").allow_exit(restart) {
        api.prevent_exit();
        state.quitting.store(false, Ordering::Release);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[tokio::test]
    async fn desktop_quit_requires_acceptance_when_another_project_is_busy() {
        let busy = Some(json!({"ready":false,"busy_workspaces":["other-project"]}));
        for accepted in [false, true] {
            let quit = confirm_if_needed(Ok(busy.clone()), |prompt| async move {
                assert!(matches!(prompt, QuitPrompt::Busy(value) if value["ready"] == false));
                accepted
            })
            .await;
            assert_eq!(quit, accepted);
        }
    }

    #[tokio::test]
    async fn desktop_quit_skips_the_dialog_for_idle_and_confirms_when_status_is_unknown() {
        for status in [Ok(None), Ok(Some(json!({"ready":true})))] {
            assert!(confirm_if_needed(status, |_| async { panic!("unexpected dialog") }).await);
        }
        for status in [Ok(Some(json!({}))), Err("timeout".into())] {
            assert!(
                !confirm_if_needed(status, |prompt| async move {
                    assert!(matches!(prompt, QuitPrompt::Unknown));
                    false
                })
                .await
            );
        }
    }

    #[test]
    fn menu_quit_confirmation_says_the_shared_backend_will_stop() {
        let locale = clat_core::client_ports::presentation::LocaleContext::new(
            clat_core::client_ports::presentation::Locale::English,
        );
        let status = json!({"ready":false,"activity":[{"project":"WXRD","items":[{"kind":"terminal","name":"zsh","running":true}]}]});
        let text = quit_confirmation_text(locale, &QuitPrompt::Busy(status.clone()));
        assert_eq!(
            text,
            crate::quit_notice::notice(locale, &status, true),
            "{text}"
        );
        assert_ne!(
            text,
            crate::quit_notice::notice(locale, &status, false),
            "{text}"
        );
        let unknown = quit_confirmation_text(locale, &QuitPrompt::Unknown);
        assert_eq!(unknown, locale.text("desktop.quit_status_unavailable"));
        assert!(
            unknown.contains("stop") || unknown.contains("Stop"),
            "{unknown}"
        );
    }

    #[test]
    fn confirmed_menu_quit_stops_the_shared_backend_before_exit() {
        assert!(quit_stops_host_after_confirm(true));
        assert!(!quit_stops_host_after_confirm(false));
    }
}
