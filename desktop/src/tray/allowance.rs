use clat_core::client_ports::host::{AccountAllowance, HostClient};
use clat_core::client_ports::presentation::{LocaleContext, UiMessage};
#[cfg(target_os = "macos")]
use objc2_app_kit::NSMenu;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
#[cfg(windows)]
use tauri::tray::{MouseButton, MouseButtonState, TrayIconEvent};
use tauri::{AppHandle, Manager, Wry};

#[derive(Default)]
pub(crate) struct State(Mutex<View>);

#[derive(Default)]
struct View {
    instance: Option<String>,
    rows: Option<Vec<AccountAllowance>>,
    refreshing: bool,
    section: Option<Section>,
}

struct Section {
    menu: Menu<Wry>,
    locale: LocaleContext,
    start: usize,
    count: usize,
}

/// Attach the section to the same native menu that the tray opens.
pub(crate) fn bind(
    app: &AppHandle,
    menu: &Menu<Wry>,
    locale: LocaleContext,
    start: usize,
    instance: Option<&str>,
) -> tauri::Result<bool> {
    let state = app.state::<State>();
    let mut view = state.0.lock().expect("tray allowances");
    let changed = view.instance.as_deref() != instance;
    if changed {
        view.instance = instance.map(str::to_owned);
        view.rows = None;
        view.refreshing = false;
    }
    view.section = instance.map(|_| Section {
        menu: menu.clone(),
        locale,
        start,
        count: 0,
    });
    view.draw(app)?;
    #[cfg(target_os = "macos")]
    super::macos::watch_allowances(app, instance.map(|_| menu));
    Ok(changed && instance.is_some())
}

#[cfg(target_os = "macos")]
pub(crate) fn clear(app: &AppHandle) {
    *app.state::<State>().0.lock().expect("tray allowances") = View::default();
    super::macos::watch_allowances(app, None);
}

#[cfg(windows)]
pub(crate) fn opens_menu(event: &TrayIconEvent) -> bool {
    matches!(
        event,
        TrayIconEvent::Click {
            button: MouseButton::Right,
            button_state: MouseButtonState::Down,
            ..
        }
    )
}

#[cfg(target_os = "macos")]
pub(super) fn prepare(app: &AppHandle, menu: &NSMenu) {
    let state = app.state::<State>();
    let mut view = state.0.lock().expect("tray allowances");
    if view
        .section
        .as_ref()
        .is_some_and(|section| std::ptr::eq(super::macos::native(&section.menu), menu))
    {
        let _ = view.draw(app);
    }
}

pub(crate) fn refresh(app: &AppHandle) {
    let state = app.state::<State>();
    let mut view = state.0.lock().expect("tray allowances");
    let Some(instance) = view.instance.clone() else {
        return;
    };
    if view.refreshing {
        return;
    }
    view.refreshing = true;
    let app = app.clone();
    std::thread::spawn(move || {
        let rows = read_host(&instance);
        #[cfg(windows)]
        let handle = app.clone();
        #[cfg(windows)]
        let _ = app.run_on_main_thread(move || finish(&handle, &instance, rows));
        #[cfg(target_os = "macos")]
        super::macos::during_tracking(move || finish(&app, &instance, rows));
    });
}

fn read_host(instance: &str) -> Option<Vec<AccountAllowance>> {
    let host = HostClient::local_host().ok().flatten()?;
    if host.instance_id() != instance {
        return None;
    }
    host.account_allowances().ok()
}

fn finish(app: &AppHandle, instance: &str, rows: Option<Vec<AccountAllowance>>) {
    let state = app.state::<State>();
    let mut view = state.0.lock().expect("tray allowances");
    if view.instance.as_deref() == Some(instance) {
        view.refreshing = false;
        if rows.is_some() {
            view.rows = rows;
        } else if view.rows.is_none() {
            view.rows = Some(Vec::new());
        }
        #[cfg(windows)]
        let _ = view.draw(app);
        #[cfg(target_os = "macos")]
        if let (Some(section), Some(rows)) = (&view.section, &view.rows) {
            let now = now_millis();
            super::macos::allowance_rows::update_visible(
                super::macos::native(&section.menu),
                |id| {
                    rows.iter()
                        .find(|row| row.provider == id)
                        .map(|row| title(section.locale, row, now))
                },
            );
        }
    }
}

impl View {
    fn draw(&mut self, app: &AppHandle) -> tauri::Result<()> {
        if let Some(section) = &mut self.section {
            section.draw(app, self.rows.as_deref(), self.refreshing)?;
        }
        Ok(())
    }
}

impl Section {
    fn draw(
        &mut self,
        app: &AppHandle,
        rows: Option<&[AccountAllowance]>,
        refreshing: bool,
    ) -> tauri::Result<()> {
        while self.count > 0 {
            self.menu.remove_at(self.start)?;
            self.count -= 1;
        }
        if rows == Some(&[]) && !refreshing {
            return Ok(());
        }
        self.line(
            app,
            "tray-allowance-label",
            self.locale.text("desktop.tray_allowance"),
        )?;
        match rows {
            Some(rows) if !rows.is_empty() => self.entries(app, rows)?,
            _ => self.line(app, "tray-allowance-loading", "…")?,
        }
        self.menu.insert(
            &PredefinedMenuItem::separator(app)?,
            self.start + self.count,
        )?;
        self.count += 1;
        Ok(())
    }

    fn line(&mut self, app: &AppHandle, id: &str, title: &str) -> tauri::Result<()> {
        let item = MenuItem::with_id(app, id, title, false, None::<&str>)?;
        self.menu.insert(&item, self.start + self.count)?;
        #[cfg(target_os = "macos")]
        if let Some(item) =
            super::macos::native(&self.menu).itemAtIndex((self.start + self.count) as isize)
        {
            super::macos::allowance_rows::strip_action(&item);
        }
        self.count += 1;
        Ok(())
    }

    fn entries(&mut self, app: &AppHandle, rows: &[AccountAllowance]) -> tauri::Result<()> {
        let now = now_millis();
        let mut ordered = rows
            .iter()
            .filter_map(|row| row.model_catalog_vendor().map(|vendor| (vendor, row)))
            .collect::<Vec<_>>();
        ordered.sort_by_key(|((position, _), _)| *position);
        for ((_, name), row) in ordered {
            let id = format!("tray-allowance-{}", row.provider);
            self.line(app, &id, &title(self.locale, row, now))?;
            #[cfg(windows)]
            self.line(app, &format!("{id}-name"), name)?;
            #[cfg(target_os = "macos")]
            if let Some(item) =
                super::macos::native(&self.menu).itemAtIndex((self.start + self.count - 1) as isize)
            {
                super::macos::allowance_rows::install(&item, &row.provider, name);
            }
        }
        Ok(())
    }
}

fn now_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

fn quota_percent(value: &str) -> String {
    value
        .trim()
        .parse::<f64>()
        .ok()
        .filter(|number| number.is_finite())
        .map(clat_core::client_ports::host::format_quota_percent)
        .unwrap_or_else(|| value.to_owned())
}

fn title(locale: LocaleContext, row: &AccountAllowance, now: u64) -> String {
    let Some(item) = &row.item else {
        return "—".into();
    };
    let value = match item.unit.as_deref() {
        Some("%") => format!("{}%", quota_percent(&item.value)),
        Some(unit) => format!("{} {unit}", item.value),
        None => item.value.clone(),
    };
    match item
        .reset_at
        .and_then(|reset| countdown(locale, reset, now))
    {
        Some(time) => format!("{value} · {time}"),
        None => value,
    }
}

fn countdown(locale: LocaleContext, reset: u64, now: u64) -> Option<String> {
    let remaining = reset
        .checked_sub(now)
        .filter(|left| *left > 0)?
        .div_ceil(60_000);
    let units = [
        ("rail.days", remaining / 1440),
        ("rail.hours", remaining % 1440 / 60),
        ("desktop.tray_allowance_minutes", remaining % 60),
    ];
    Some(
        units
            .into_iter()
            .filter(|&(_, count)| count > 0)
            .take(2)
            .map(|(key, count)| locale.render(&UiMessage::new(key).arg("count", count)))
            .collect::<Vec<_>>()
            .join(" "),
    )
}

#[cfg(test)]
mod tests {
    use super::quota_percent;

    #[test]
    fn quota_percent_rounds_finite_text_and_keeps_unreadable_text() {
        assert_eq!(quota_percent("13.230000000000004"), "13.23");
        assert_eq!(quota_percent(" 99 "), "99");
        assert_eq!(quota_percent("nan"), "nan");
        assert_eq!(quota_percent("not-a-number"), "not-a-number");
    }
}
