use crate::app::Desktop;
use clat_core::client_ports::presentation::{SharedUiEdit, SharedUiSettings, UiMessage};
use serde_json::{Value, json};
use tauri::Manager;
use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogKind};

pub(crate) fn guard(window: &tauri::WebviewWindow) -> Result<(), UiMessage> {
    let url = window.url().map_err(|e| e.to_string())?;
    if window.label() != "main" || !crate::policy::permitted_page(url.as_str()) {
        return Err(UiMessage::new("desktop.command_forbidden"));
    }
    if url.host_str() == Some("127.0.0.1")
        && window
            .state::<Desktop>()
            .host
            .lock()
            .map_err(|_| UiMessage::new("desktop.state_unavailable"))?
            .is_none()
    {
        return Err(UiMessage::new("desktop.host_unverified"));
    }
    Ok(())
}

#[derive(serde::Serialize)]
pub struct OpenSourceNotices {
    product: String,
    editor: String,
}

#[tauri::command]
pub fn desktop_open_source_notices(
    window: tauri::WebviewWindow,
) -> Result<OpenSourceNotices, UiMessage> {
    guard(&window)?;
    Ok(OpenSourceNotices {
        product: clat_core::client_ports::legal::product_text().to_owned(),
        editor: clat_core::client_ports::legal::editor_text().to_owned(),
    })
}

#[tauri::command]
pub fn desktop_open_browser(window: tauri::WebviewWindow, url: String) -> Result<(), UiMessage> {
    use tauri_plugin_opener::OpenerExt;

    guard(&window)?;
    let url = crate::policy::browser_destination(&url)
        .ok_or_else(|| UiMessage::new("web.open_url_failed"))?;
    window
        .opener()
        .open_url(url.as_str(), None::<&str>)
        .map_err(|_| UiMessage::new("web.open_url_failed"))
}

#[tauri::command]
pub async fn desktop_info(
    window: tauri::WebviewWindow,
    app: tauri::AppHandle,
) -> Result<Value, UiMessage> {
    guard(&window)?;
    tauri::async_runtime::spawn_blocking(move || -> Result<Value, UiMessage> {
        let state = app.state::<Desktop>();
        let host = state.host.lock().map_err(|_| UiMessage::new("desktop.state_unavailable"))?.clone();
        let host_version = host.as_ref().and_then(|host| host.description().ok())
            .and_then(|d|d["product_version"].as_str().map(str::to_owned));
        let host_connected = host_version.is_some();
        let host_status = host.as_ref().and_then(|host| host.runtime_status().ok());
        let backend_pending = host_version.as_deref().and_then(|v|semver::Version::parse(v).ok())
            .is_some_and(|v|v < semver::Version::parse(env!("CARGO_PKG_VERSION")).expect("package version"));
        let update = state.updates.lock().map_err(|_| UiMessage::new("desktop.update_state_unavailable"))?;
        let auto_check = crate::localization::path(&app)
            .and_then(|path| SharedUiSettings::load(&path))
            .map_or(update.auto_check, |settings| settings.auto_check);
        let connection_error = state.connection_error.lock().map_err(|_| UiMessage::new("desktop.state_unavailable"))?.clone();
        Ok(json!({"desktopVersion":env!("CARGO_PKG_VERSION"),"backendVersion":env!("CARGO_PKG_VERSION"),
            "hostVersion":host_version,"hostInstance":host.as_ref().map(|v|v.instance_id()),"hostConnected":host_connected,"startupLoading":state.startup.loading(),"backendError":state.backend_error,"connectionError":connection_error.as_ref().map(|e|&e.raw),"connectionPresentation":connection_error.as_ref().map(|e|e.message()),
            "hostStatus":host_status,"backendPending":backend_pending,
            "autoCheck":auto_check,"updateStatus":update.status.as_ref().map(|m|crate::localization::context(&app).render(m)),"updatePresentation":update.status,"updateAvailable":update.pending.is_some(),
            "downloaded":update.bytes.is_some(),"updateBusy":update.busy(),"updatePhase":update.phase.id(),"updateCancellable":update.cancellable(),
            "updateVersion":update.pending.as_ref().map(|u|u.version.clone()),"updateReceived":update.received,"updateTotal":update.total}))
    }).await.map_err(|_| UiMessage::new("desktop.info_worker_failed"))?
}

/// Apply a verified, pending packaged backend only after the caller's
/// workbench draft guards approve. A second native-side Host identity and
/// idle check prevents racing a busy or replaced Host.
#[tauri::command]
pub async fn desktop_activate_backend(
    window: tauri::WebviewWindow,
    app: tauri::AppHandle,
) -> Result<(), UiMessage> {
    guard(&window)?;
    tauri::async_runtime::spawn_blocking(
        move || -> Result<(), clat_core::client_ports::presentation::PresentedText> {
            let state = app.state::<Desktop>();
            let _connection = state
                .connection
                .lock()
                .map_err(|_| UiMessage::new("desktop.state_unavailable"))?;
            let current = state
                .host
                .lock()
                .map_err(|_| UiMessage::new("desktop.state_unavailable"))?
                .clone()
                .ok_or_else(|| UiMessage::new("desktop.host_unverified"))?;
            let backend = state
                .backend
                .as_ref()
                .ok_or_else(|| UiMessage::new("desktop.backend_reinstall"))?;
            let successor = backend.activate_pending(&current)?;
            crate::startup::save_project(&app, &successor)?;
            crate::app::connected(&app, successor).map_err(Into::into)
        },
    )
    .await
    .map_err(|_| UiMessage::new("desktop.project_worker_failed"))?
    .map_err(|error| error.message())
}

#[tauri::command]
pub async fn desktop_open_project(
    window: tauri::WebviewWindow,
    app: tauri::AppHandle,
) -> Result<(), UiMessage> {
    guard(&window)?;
    tauri::async_runtime::spawn_blocking(
        move || -> Result<(), clat_core::client_ports::presentation::PresentedText> {
            let Some(path) = app.dialog().file().blocking_pick_folder() else {
                return Ok(());
            };
            let path = path.into_path().map_err(|e| e.to_string())?;
            let trust =
                if clat_core::client_ports::host::PackagedBackend::project_needs_trust_presented(
                    &path,
                )
                .map_err(|e| e.message())?
                {
                    app.dialog()
                        .message(crate::localization::message(
                            &app,
                            "desktop.trust_body",
                            "path",
                            path.display().to_string(),
                        ))
                        .title(crate::localization::text(&app, "desktop.trust_title"))
                        .kind(MessageDialogKind::Warning)
                        .buttons(MessageDialogButtons::OkCancelCustom(
                            crate::localization::text(&app, "common.confirm").into(),
                            crate::localization::text(&app, "common.cancel").into(),
                        ))
                        .blocking_show()
                } else {
                    true
                };
            if !trust {
                return Err(UiMessage::new("desktop.trust_denied").into());
            }
            let state = app.state::<Desktop>();
            let _connection = state
                .connection
                .lock()
                .map_err(|_| UiMessage::new("desktop.state_unavailable"))?;
            state.startup.cancel();
            let backend = state
                .backend
                .as_ref()
                .ok_or_else(|| UiMessage::new("desktop.backend_reinstall"))?;
            let client = backend.open_project_presented(&path, trust)?;
            crate::startup::save_project(&app, &client)?;
            crate::app::connected(&app, client).map_err(Into::into)
        },
    )
    .await
    .map_err(|_| UiMessage::new("desktop.project_worker_failed"))?
    .map_err(|e| e.message())
}

#[tauri::command]
pub async fn desktop_retry_project(
    window: tauri::WebviewWindow,
    app: tauri::AppHandle,
) -> Result<(), UiMessage> {
    guard(&window)?;
    tauri::async_runtime::spawn_blocking(move || {
        crate::startup::retry(&app).map_err(|e| e.message())
    })
    .await
    .map_err(|_| UiMessage::new("desktop.project_worker_failed"))?
}

#[tauri::command]
pub async fn desktop_refresh_accessibility(
    window: tauri::WebviewWindow,
    app: tauri::AppHandle,
) -> Result<(), UiMessage> {
    guard(&window)?;
    let address = window.url().map_err(|e| e.to_string())?;
    tauri::async_runtime::spawn_blocking(move || refresh_accessibility(&app, address.as_str()))
        .await
        .map_err(|_| UiMessage::new("desktop.project_worker_failed"))?
        .map_err(|error| error.message())
}

fn refresh_accessibility(
    app: &tauri::AppHandle,
    address: &str,
) -> Result<(), clat_core::client_ports::presentation::PresentedText> {
    let state = app.state::<Desktop>();
    let _connection = state
        .connection
        .lock()
        .map_err(|_| UiMessage::new("desktop.state_unavailable"))?;
    if !cfg!(target_os = "macos")
        || state
            .updates
            .lock()
            .map_err(|_| UiMessage::new("desktop.update_state_unavailable"))?
            .busy()
    {
        return Err(UiMessage::new("cua_settings.restart_unavailable").into());
    }
    let current = state
        .host
        .lock()
        .map_err(|_| UiMessage::new("desktop.state_unavailable"))?
        .as_ref()
        .ok_or_else(|| UiMessage::new("desktop.host_unverified"))?
        .for_browser_url(address)?;
    let backend = state
        .backend
        .as_ref()
        .ok_or_else(|| UiMessage::new("desktop.backend_missing"))?;
    crate::startup::save_project(app, &current)?;
    let client = match backend.restart_for_accessibility(&current) {
        Ok(client) => client,
        Err(error) => {
            // If startup failed after the old Host stopped, present the saved
            // project retry on the welcome screen. Busy Hosts stay attached.
            if current.description().is_err() {
                state
                    .host
                    .lock()
                    .map_err(|_| UiMessage::new("desktop.state_unavailable"))?
                    .take();
                *state
                    .connection_error
                    .lock()
                    .map_err(|_| UiMessage::new("desktop.state_unavailable"))? =
                    Some(error.clone());
                crate::app::welcome(app)?;
            }
            return Err(error);
        }
    };
    crate::app::connected_at(app, client, Some("/settings/computer-use")).map_err(Into::into)
}

#[tauri::command]
pub async fn desktop_check_update(
    window: tauri::WebviewWindow,
    app: tauri::AppHandle,
) -> Result<(), UiMessage> {
    guard(&window)?;
    crate::update::check(&app).await
}
#[tauri::command]
pub async fn desktop_download_update(
    window: tauri::WebviewWindow,
    app: tauri::AppHandle,
) -> Result<(), UiMessage> {
    guard(&window)?;
    crate::update::download(&app).await
}
#[tauri::command]
pub async fn desktop_install_update(
    window: tauri::WebviewWindow,
    app: tauri::AppHandle,
) -> Result<(), UiMessage> {
    guard(&window)?;
    crate::update::install(&app).await
}
#[tauri::command]
pub fn desktop_cancel_update(
    window: tauri::WebviewWindow,
    app: tauri::AppHandle,
) -> Result<(), UiMessage> {
    guard(&window)?;
    crate::update::cancel(&app)
}
#[tauri::command]
pub fn desktop_locale(
    window: tauri::WebviewWindow,
    app: tauri::AppHandle,
) -> Result<Value, UiMessage> {
    guard(&window)?;
    Ok(crate::localization::payload(&app))
}
#[tauri::command]
pub fn desktop_preferences(
    window: tauri::WebviewWindow,
    app: tauri::AppHandle,
    auto_check: Option<bool>,
    language: Option<String>,
) -> Result<Value, UiMessage> {
    guard(&window)?;
    crate::localization::save(&app, auto_check, language)
}

#[tauri::command]
pub fn desktop_shared_settings(
    window: tauri::WebviewWindow,
    app: tauri::AppHandle,
    edit: Option<SharedUiEdit>,
) -> Result<SharedUiSettings, UiMessage> {
    guard(&window)?;
    let path = crate::localization::path(&app)?;
    if let Some(edit) = edit {
        return SharedUiSettings::save(&path, edit).map_err(Into::into);
    }
    SharedUiSettings::load(&path).map_err(Into::into)
}

#[tauri::command]
pub fn desktop_quit(window: tauri::WebviewWindow, app: tauri::AppHandle) -> Result<(), UiMessage> {
    guard(&window)?;
    crate::quit::request(&app)
}
#[tauri::command]
pub async fn desktop_stop_host(
    window: tauri::WebviewWindow,
    app: tauri::AppHandle,
) -> Result<(), UiMessage> {
    guard(&window)?;
    tauri::async_runtime::spawn_blocking(move || -> Result<(), UiMessage> {
        let confirmed = app
            .dialog()
            .message(crate::localization::text(&app, "desktop.stop_body"))
            .title(crate::localization::text(&app, "desktop.stop"))
            .kind(MessageDialogKind::Warning)
            .buttons(MessageDialogButtons::OkCancelCustom(
                crate::localization::text(&app, "common.confirm").into(),
                crate::localization::text(&app, "common.cancel").into(),
            ))
            .blocking_show();
        if !confirmed {
            return Ok(());
        }
        let state = app.state::<Desktop>();
        let _connection = state
            .connection
            .lock()
            .map_err(|_| UiMessage::new("desktop.state_unavailable"))?;
        state.startup.cancel();
        state
            .backend
            .as_ref()
            .ok_or_else(|| UiMessage::new("desktop.backend_missing"))?
            .stop_host()?;
        state
            .host
            .lock()
            .map_err(|_| UiMessage::new("desktop.state_unavailable"))?
            .take();
        crate::app::welcome(&app).map_err(Into::into)
    })
    .await
    .map_err(|_| UiMessage::new("desktop.stop_worker_failed"))?
}

/// Choose a path only; the workbench still requests explicit trust and mounting.
#[tauri::command]
pub async fn desktop_pick_directory(
    window: tauri::WebviewWindow,
    app: tauri::AppHandle,
) -> Result<Option<String>, UiMessage> {
    guard(&window)?;
    tauri::async_runtime::spawn_blocking(move || {
        app.dialog()
            .file()
            .blocking_pick_folder()
            .map(|path| {
                path.into_path()
                    .map(|path| path.to_string_lossy().into_owned())
                    .map_err(|_| UiMessage::new("desktop.project_worker_failed"))
            })
            .transpose()
    })
    .await
    .map_err(|_| UiMessage::new("desktop.project_worker_failed"))?
}
