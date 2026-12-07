use super::{Settings, activity, discovery, open, stop};
use crate::computer_use::Live;
use crate::tray::{self, Recent};
use clat_core::client_ports::{
    host::HostClient,
    presentation::{Locale, LocaleContext, UiMessage},
};
use serde_json::Value;
use std::sync::Mutex;
use tauri::{
    Manager,
    menu::{Menu, MenuItem, PredefinedMenuItem},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
};

const ID: &str = "clat-host";

#[derive(Clone, Debug, Eq, PartialEq)]
struct Runtime {
    instance: String,
    version: String,
    busy: bool,
}

impl Runtime {
    fn parse(instance: &str, value: &Value) -> Option<Self> {
        if value["instance_id"].as_str()? != instance {
            return None;
        }
        let version = value["product_version"].as_str()?;
        semver::Version::parse(version).ok()?;
        Some(Self {
            instance: instance.into(),
            version: version.into(),
            busy: !value["ready"].as_bool()?,
        })
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct View {
    runtime: Option<Runtime>,
    update: Option<String>,
    locale: Locale,
    recent: Vec<Recent>,
}

impl View {
    pub(super) fn read(
        config: &Settings,
        was_visible: bool,
        release: Option<&Value>,
        installed: &str,
    ) -> Option<Self> {
        let runtime = match HostClient::local_runtime_observation() {
            Ok(Some((client, status))) => Runtime::parse(client.instance_id(), &status),
            Ok(None) => return None,
            Err(_) if !was_visible => return None,
            Err(_) => None,
        };
        let update =
            if runtime.is_some() && discovery::automatic_checks_enabled(&config.preferences) {
                available_update(release, installed, &crate::update::target())
            } else {
                None
            };
        Some(Self {
            runtime,
            update,
            locale: config.locale().locale,
            recent: tray::load_at(&config.preferences),
        })
    }

    fn status(&self) -> &'static str {
        match self.runtime.as_ref() {
            None => "desktop.tray_host_unknown",
            Some(runtime) if runtime.busy => "desktop.tray_host_busy",
            Some(_) => "desktop.tray_host_idle",
        }
    }

    fn version(&self, locale: &LocaleContext) -> Option<String> {
        let runtime = self.runtime.as_ref()?;
        let key = if self.update.is_some() {
            "desktop.tray_host_update"
        } else {
            "desktop.tray_host_version"
        };
        let mut label = UiMessage::new(key).arg("version", runtime.version.clone());
        if let Some(update) = &self.update {
            label = label.arg("update", update.clone());
        }
        Some(locale.render(&label))
    }
}

fn available_update(release: Option<&Value>, installed: &str, target: &str) -> Option<String> {
    crate::policy::validate_update(release?, installed, target)
        .ok()
        .map(|(version, _)| version)
}

fn build(
    app: &tauri::AppHandle,
    view: &View,
    live: Option<&Live>,
) -> tauri::Result<(Menu<tauri::Wry>, usize)> {
    let locale = LocaleContext::new(view.locale);
    let menu = Menu::new(app)?;
    let item = |id: &str, title: &str, enabled| -> tauri::Result<()> {
        menu.append(&MenuItem::with_id(app, id, title, enabled, None::<&str>)?)
    };
    item("host-state", locale.text(view.status()), false)?;
    if let Some(version) = view.version(&locale) {
        item(tray::OPEN_UPDATE, &version, view.update.is_some())?;
    }
    menu.append(&PredefinedMenuItem::separator(app)?)?;
    let allowance_start = menu.items()?.len();
    if let Some(live) = live {
        menu.append(&activity::submenu(app, &locale, live)?)?;
        menu.append(&PredefinedMenuItem::separator(app)?)?;
    }
    if !view.recent.is_empty() {
        item(
            "tray-recent-label",
            locale.text("desktop.tray_recent"),
            false,
        )?;
        let first_recent = menu.items()?.len();
        for row in &view.recent {
            tray::append_recent(app, &menu, &locale, row)?;
        }
        let projects = view.recent.iter().map(tray::project_name).collect();
        tray::macos::style(app, &menu, projects, first_recent)?;
        menu.append(&PredefinedMenuItem::separator(app)?)?;
    }
    item("tray-settings", locale.text("desktop.tray_settings"), true)?;
    if let Some(runtime) = &view.runtime {
        item(
            &format!("host-stop:{}", runtime.instance),
            locale.text("desktop.menu_quit"),
            true,
        )?;
    }
    Ok((menu, allowance_start))
}

fn refresh(
    app: &tauri::AppHandle,
    config: &Settings,
    view: Option<&View>,
    live: Option<&Live>,
) -> tauri::Result<()> {
    let tray = app.tray_by_id(ID);
    let Some(view) = view else {
        crate::tray::allowance::clear(app);
        remember(app, None);
        return tray.map_or(Ok(()), |tray| tray.set_visible(false));
    };
    let live = live.filter(|live| {
        view.runtime
            .as_ref()
            .is_some_and(|runtime| runtime.instance == live.host.instance_id())
    });
    let (menu, allowance_start) = build(app, view, live)?;
    let prefetch = crate::tray::allowance::bind(
        app,
        &menu,
        LocaleContext::new(view.locale),
        allowance_start,
        view.runtime
            .as_ref()
            .map(|runtime| runtime.instance.as_str()),
    )?;
    if prefetch {
        crate::tray::allowance::refresh(app);
    }
    remember(app, Some(&menu));
    if let Some(tray) = tray {
        tray.set_menu(Some(menu))?;
        return tray.set_visible(true);
    }
    let config = config.clone();
    TrayIconBuilder::with_id(ID)
        .menu(&menu)
        .icon(tauri::include_image!("icons/clat-stat.png"))
        .icon_as_template(false)
        .tooltip("CLAT")
        .show_menu_on_left_click(false)
        .on_tray_icon_event(move |tray, event| {
            if opens_desktop(&event) {
                activate(tray.app_handle(), &config, "tray-open");
            }
        })
        .build(app)?;
    Ok(())
}

fn remember(app: &tauri::AppHandle, menu: Option<&Menu<tauri::Wry>>) {
    if let Some(state) = app.try_state::<State>() {
        *state.menu.lock().expect("host menu") = menu.cloned();
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Presentation {
    Title,
    Rebuild,
}

fn same_except_update(current: &View, next: &View) -> bool {
    current.runtime == next.runtime
        && current.locale == next.locale
        && current.recent == next.recent
        && current.update != next.update
}

fn presentation(current: &Option<View>, next: &Option<View>, open: bool) -> Presentation {
    match (open, current, next) {
        (true, Some(current), Some(next)) if same_except_update(current, next) => {
            Presentation::Title
        }
        _ => Presentation::Rebuild,
    }
}

fn apply_open_version(menu: &Mutex<Option<Menu<tauri::Wry>>>, view: &View) -> bool {
    let item = {
        let guard = menu.lock().expect("host menu");
        let Some(menu) = guard.as_ref() else {
            return false;
        };
        let Some(kind) = menu.get(tray::OPEN_UPDATE) else {
            return false;
        };
        kind.as_menuitem().cloned()
    };
    let Some(item) = item else {
        return false;
    };
    let Some(title) = view.version(&LocaleContext::new(view.locale)) else {
        return false;
    };
    item.set_text(title).is_ok() && item.set_enabled(view.update.is_some()).is_ok()
}

#[derive(Default)]
pub(super) struct State {
    host: Mutex<Option<View>>,
    live: Mutex<Option<Live>>,
    menu: Mutex<Option<Menu<tauri::Wry>>>,
}

pub(super) fn host_changed(app: &tauri::AppHandle, config: &Settings, view: Option<View>) {
    let state = app.state::<State>();
    let mut current = state.host.lock().expect("host tray");
    if *current == view {
        return;
    }
    // Replacing the menu while it is open dismisses the popup.
    let open = app
        .try_state::<super::Recheck>()
        .is_some_and(|recheck| recheck.is_open());
    if presentation(&current, &view, open) == Presentation::Title
        && let Some(next) = view.as_ref()
        && apply_open_version(&state.menu, next)
    {
        *current = view;
        return;
    }
    let live = state.live.lock().expect("computer use tray");
    let done = refresh(app, config, view.as_ref(), live.as_ref());
    if current.as_ref().map(|view| view.locale) != view.as_ref().map(|view| view.locale) {
        let _ = activity::refresh(app, &config.locale(), live.as_ref());
    }
    if done.is_ok() {
        *current = view;
    }
}

pub(super) fn activity_changed(app: &tauri::AppHandle, config: &Settings, live: Option<Live>) {
    let state = app.state::<State>();
    let view = state.host.lock().expect("host tray");
    let mut current = state.live.lock().expect("computer use tray");
    let _ = refresh(app, config, view.as_ref(), live.as_ref());
    let _ = activity::refresh(app, &config.locale(), live.as_ref());
    *current = live;
}

fn opens_desktop(event: &TrayIconEvent) -> bool {
    matches!(
        event,
        TrayIconEvent::Click {
            button: MouseButton::Left,
            button_state: MouseButtonState::Up,
            ..
        }
    )
}

pub(super) fn activate(app: &tauri::AppHandle, config: &Settings, id: &str) {
    if let Some((action, row)) = id.strip_prefix("cua:").and_then(|id| id.split_once(':')) {
        let state = app.state::<State>();
        if let Some(live) = state.live.lock().expect("computer use tray").as_ref()
            && let Some(activity) = live
                .activities
                .iter()
                .find(|activity| activity.target.run_id == row)
        {
            activity::activate(app, config, action, &live.host, &activity.target);
        }
    } else if let Some(instance) = id.strip_prefix("host-stop:") {
        stop(app, config.clone(), instance.to_owned());
    } else if matches!(
        id,
        "tray-open" | "tray-tasks" | "tray-settings" | tray::OPEN_UPDATE
    ) || (id.starts_with("tray-recent-") && id != "tray-recent-label")
    {
        open(app, config.clone(), id.to_owned());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn host_menu_opens_desktop_only_on_left_button_release() {
        let click = |button, button_state| TrayIconEvent::Click {
            id: ID.into(),
            position: tauri::PhysicalPosition::new(0.0, 0.0),
            rect: tauri::Rect::default(),
            button,
            button_state,
        };
        assert!(opens_desktop(&click(
            MouseButton::Left,
            MouseButtonState::Up
        )));
        for (button, state) in [
            (MouseButton::Left, MouseButtonState::Down),
            (MouseButton::Right, MouseButtonState::Down),
            (MouseButton::Right, MouseButtonState::Up),
            (MouseButton::Middle, MouseButtonState::Up),
        ] {
            assert!(!opens_desktop(&click(button, state)));
        }
    }

    #[test]
    fn host_menu_uses_only_observed_instance_and_version() {
        let status = json!({"instance_id":"live","product_version":"2.2.0","ready":false});
        let runtime = Runtime::parse("live", &status).unwrap();
        assert_eq!(runtime.version, "2.2.0");
        assert!(runtime.busy);
        assert!(Runtime::parse("previous", &status).is_none());
        assert!(Runtime::parse("live", &json!({"instance_id":"live","ready":true})).is_none());
    }

    #[test]
    fn host_menu_update_requires_a_newer_installable_desktop_release() {
        let target = "darwin-aarch64";
        let valid = json!({"version":"2.3.0","platforms":{(target):{"url":"https://github.com/artec/clat/releases/download/v2.3.0/clat-desktop-v2.3.0-macos-arm64.app.tar.gz"}}});
        assert_eq!(
            available_update(Some(&valid), "2.2.0", target).as_deref(),
            Some("2.3.0")
        );
        assert!(available_update(Some(&valid), "2.3.0", target).is_none());
        assert!(available_update(Some(&valid), "2.2.0", "darwin-x86_64").is_none());
        assert!(available_update(None, "2.2.0", target).is_none());
    }

    fn view(update: Option<&str>, locale: Locale) -> View {
        View {
            runtime: Some(Runtime {
                instance: "live".into(),
                version: "2.4.4".into(),
                busy: false,
            }),
            update: update.map(str::to_owned),
            locale,
            recent: Vec::new(),
        }
    }

    #[test]
    fn host_menu_updates_only_the_version_row_while_open() {
        let current = view(None, Locale::English);
        let newer = view(Some("2.5.0"), Locale::English);
        assert_eq!(
            presentation(&Some(current.clone()), &Some(newer.clone()), true),
            Presentation::Title
        );
        assert_eq!(
            presentation(&Some(current.clone()), &Some(newer.clone()), false),
            Presentation::Rebuild
        );
        let mut translated = newer.clone();
        translated.locale = Locale::Simplified;
        assert_eq!(
            presentation(&Some(current.clone()), &Some(translated), true),
            Presentation::Rebuild
        );
        assert_eq!(
            presentation(&Some(current), &None, true),
            Presentation::Rebuild
        );
    }

    #[test]
    fn host_menu_shows_a_release_recorded_by_tui_or_desktop() {
        let root = std::env::temp_dir().join(format!(
            "clat-observed-release-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let preferences = root.join("preferences.json");
        let target = "darwin-aarch64";
        let release = json!({
            "version": "2.3.0",
            "platforms": {
                target: {
                    "url": "https://github.com/artec/clat/releases/download/v2.3.0/clat-desktop-v2.3.0-macos-arm64.app.tar.gz"
                }
            }
        });
        discovery::notify_observed_release(Some(&preferences), &release, "2.2.0");
        let recorded = discovery::load_observed_release(&preferences).unwrap();
        assert_eq!(
            available_update(Some(&recorded), "2.2.0", target).as_deref(),
            Some("2.3.0")
        );
        assert!(available_update(Some(&recorded), "2.3.0", target).is_none());
        let _ = std::fs::remove_dir_all(root);
    }
}
