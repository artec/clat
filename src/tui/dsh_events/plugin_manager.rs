use super::*;
use crate::dsh::{client::DshApiError, plugins as api};

mod view;

pub(super) struct Panel {
    catalog: Option<api::Catalog>,
    entries: bool,
    mode: Mode,
    selected: usize,
    list_selection: usize,
    visible: bool,
    request: u64,
    pending: bool,
    install: Option<Installation>,
    notice: Vec<String>,
}

struct Installation {
    id: String,
    cancelling: bool,
    can_cancel: bool,
    status: Option<&'static str>,
}

enum Mode {
    List,
    Spec(String),
    Confirm(Review),
    Detail(Vec<String>),
    Versions {
        name: String,
        installed: String,
        registry: Option<String>,
        versions: Vec<api::Version>,
    },
}

struct Review {
    label: &'static str,
    values: Vec<String>,
    action: api::Action,
}

impl Default for Panel {
    fn default() -> Self {
        Self {
            catalog: None,
            entries: false,
            mode: Mode::List,
            selected: 0,
            list_selection: 0,
            visible: true,
            request: 0,
            pending: false,
            install: None,
            notice: Vec::new(),
        }
    }
}

impl Panel {
    fn back(&mut self) {
        if self.pending || matches!(self.mode, Mode::List) {
            self.visible = false;
        } else {
            self.list();
        }
    }

    fn list(&mut self) {
        self.mode = Mode::List;
        self.selected = self.list_selection;
    }

    fn show(&mut self, mode: Mode) {
        if matches!(self.mode, Mode::List) {
            self.list_selection = self.selected;
        }
        self.mode = mode;
        self.selected = 0;
    }

    fn list_len(&self) -> usize {
        self.catalog.as_ref().map_or(0, |catalog| {
            if self.entries {
                catalog.entries.len()
            } else {
                catalog.bundles.len()
            }
        })
    }

    fn load(&mut self, catalog: api::Catalog) {
        let prior = self.catalog.as_ref().and_then(|catalog| {
            if self.entries {
                catalog.entries.get(self.selected).map(|row| &row.entry_id)
            } else {
                catalog.bundles.get(self.selected).map(|row| &row.name)
            }
        });
        let index = if self.entries {
            catalog
                .entries
                .iter()
                .position(|row| Some(&row.entry_id) == prior)
        } else {
            catalog
                .bundles
                .iter()
                .position(|row| Some(&row.name) == prior)
        };
        self.selected = index.unwrap_or(0);
        self.catalog = Some(catalog);
    }

    fn accept(&mut self, result: Result<api::Reply, DshApiError>, locale: LocaleContext) {
        self.pending = false;
        self.install = None;
        match result {
            Ok(api::Reply::Loaded(catalog)) => self.load(catalog),
            Ok(api::Reply::Details(name, document)) => {
                let text = match document {
                    api::Document::Found { markdown } => markdown,
                    api::Document::None => locale.text("tui.dsh_plugin_no_details").into(),
                };
                self.show(Mode::Detail(vec![name, text]));
            }
            Ok(api::Reply::Reviewed(reviewed)) => {
                let values = view::install_values(&reviewed, locale);
                self.confirm(
                    "tui.dsh_plugin_confirm_install",
                    values,
                    api::Action::Install {
                        reviewed,
                        request: uuid::Uuid::new_v4().to_string(),
                    },
                );
            }
            Ok(api::Reply::Versions(
                name,
                api::Versions::Listed {
                    installed,
                    registry,
                    versions,
                },
            )) => {
                self.show(Mode::Versions {
                    name,
                    installed,
                    registry,
                    versions,
                });
            }
            Ok(api::Reply::Versions(_, api::Versions::Refused { problem })) => {
                self.failure(&problem, locale);
            }
            Ok(api::Reply::Changed(change, restore, catalog)) => {
                self.notice = view::receipt(&change, restore.as_ref(), locale);
                match catalog {
                    Ok(catalog) => self.load(catalog),
                    Err(_) => {
                        self.catalog = None;
                        self.notice
                            .push(locale.text("tui.dsh_plugin_refresh_needed").into());
                    }
                }
            }
            Ok(api::Reply::Cancellation(_)) => {}
            Err(error) => self.failure(&error.code, locale),
        }
    }

    fn accept_cancellation(&mut self, result: Result<api::Reply, DshApiError>) {
        let Some(install) = self.install.as_mut().filter(|install| install.cancelling) else {
            return;
        };
        install.cancelling = false;
        let (key, can_retry) = match result {
            Ok(api::Reply::Cancellation(api::Cancellation::Cancelled)) => {
                ("tui.dsh_plugin_cancel_wait_result", false)
            }
            Ok(api::Reply::Cancellation(api::Cancellation::TooLate)) => {
                ("tui.dsh_plugin_cancel_too_late", false)
            }
            Ok(api::Reply::Cancellation(api::Cancellation::NotRunning)) => {
                ("tui.dsh_plugin_cancel_not_running", true)
            }
            _ => ("tui.dsh_plugin_cancel_unconfirmed", true),
        };
        install.status = Some(key);
        install.can_cancel = can_retry;
    }

    fn request_install_cancellation(&mut self, key: KeyEvent) -> Option<api::Action> {
        if !matches!(key.code, KeyCode::Char('c' | 'C'))
            || key
                .modifiers
                .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
        {
            return None;
        }
        let install = self
            .install
            .as_mut()
            .filter(|install| install.can_cancel && !install.cancelling)?;
        install.cancelling = true;
        install.status = Some("tui.dsh_plugin_cancelling");
        Some(api::Action::CancelInstall(install.id.clone()))
    }

    fn failure(&mut self, code: &str, locale: LocaleContext) {
        let key = match code {
            "http-404" | "gateway/invocation-unavailable" => "tui.dsh_plugin_unavailable",
            "plugin-stale" => "tui.dsh_plugin_refresh_needed",
            "plugin-inspect-not-a-bundle" => "tui.dsh_plugin_not_bundle",
            "plugin-inspect-already-installed" => "tui.dsh_plugin_already_installed",
            "transport" | "protocol" | "plugin-outcome-unknown" => "tui.dsh_plugin_unknown",
            _ => "tui.dsh_plugin_refused",
        };
        if matches!(
            key,
            "tui.dsh_plugin_refresh_needed" | "tui.dsh_plugin_unknown"
        ) {
            self.catalog = None;
        }
        self.notice = vec![locale.text(key).into()];
    }

    fn confirm(&mut self, label: &'static str, values: Vec<String>, action: api::Action) {
        self.show(Mode::Confirm(Review {
            label,
            values,
            action,
        }));
    }

    fn key(&mut self, key: KeyEvent, locale: LocaleContext) -> Option<api::Action> {
        if key.code == KeyCode::Esc {
            self.back();
            return None;
        }
        if self.pending {
            return self.request_install_cancellation(key);
        }
        if key.modifiers == KeyModifiers::CONTROL && matches!(key.code, KeyCode::Char('r' | 'R')) {
            if !matches!(self.mode, Mode::List) {
                self.list();
            }
            return Some(api::Action::Load);
        }
        if key
            .modifiers
            .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
        {
            return None;
        }
        if let Mode::Spec(spec) = &mut self.mode {
            return Self::spec_key(spec, key.code);
        }
        let delta = match key.code {
            KeyCode::Up => Some(-1),
            KeyCode::Down => Some(1),
            KeyCode::PageUp => Some(-10),
            KeyCode::PageDown => Some(10),
            _ => None,
        };
        if let Some(delta) = delta {
            self.scroll(delta);
            return None;
        }
        match &self.mode {
            Mode::Confirm(_) if key.code == KeyCode::Enter => {
                if let Mode::Confirm(review) = std::mem::replace(&mut self.mode, Mode::List) {
                    self.selected = self.list_selection;
                    return Some(review.action);
                }
                None
            }
            Mode::Versions { .. } if key.code == KeyCode::Enter => {
                if let Some(review) = self.update_review() {
                    self.confirm(review.label, review.values, review.action);
                }
                None
            }
            Mode::List => self.list_key(key.code, locale),
            _ => None,
        }
    }

    fn spec_key(spec: &mut String, code: KeyCode) -> Option<api::Action> {
        match code {
            KeyCode::Char(ch) if !ch.is_control() && spec.len() < 2048 => spec.push(ch),
            KeyCode::Backspace => {
                spec.pop();
            }
            KeyCode::Enter if !spec.trim().is_empty() => {
                return Some(api::Action::Inspect {
                    spec: spec.trim().into(),
                    known: None,
                });
            }
            _ => {}
        }
        None
    }

    fn scroll(&mut self, delta: isize) {
        let end = match &self.mode {
            Mode::List => self.list_len().saturating_sub(1),
            Mode::Versions { versions, .. } => versions.len().saturating_sub(1),
            _ => usize::MAX,
        };
        self.selected = self.selected.saturating_add_signed(delta).min(end);
    }

    fn list_key(&mut self, code: KeyCode, locale: LocaleContext) -> Option<api::Action> {
        if code == KeyCode::Tab {
            self.entries = !self.entries;
            self.selected = 0;
            return None;
        }
        let catalog = self.catalog.as_ref()?;
        if self.entries {
            let row = catalog.entries.get(self.selected)?;
            if matches!(code, KeyCode::Enter | KeyCode::F(2)) {
                self.show(Mode::Detail(view::entry_details(row, locale)));
                return None;
            }
            let review = Self::entry_review(code, row)?;
            self.confirm(review.label, review.values, review.action);
            return None;
        }
        if matches!(code, KeyCode::Char('i' | 'I')) {
            self.show(Mode::Spec(String::new()));
            return None;
        }
        let row = catalog.bundles.get(self.selected)?;
        let language = locale.locale.id().to_owned();
        let review = match code {
            KeyCode::Enter | KeyCode::F(2) => {
                return Some(api::Action::Details {
                    name: row.name.clone(),
                    language,
                });
            }
            KeyCode::Char('u' | 'U') if row.update.as_deref() == Some("registry") => {
                return Some(api::Action::Versions(row.name.clone()));
            }
            KeyCode::Char(' ')
                if row.install_target.is_some()
                    && !row.usable()
                    && row.read_only_reason.is_none() =>
            {
                let target = row.install_target.as_ref()?;
                return Some(api::Action::Inspect {
                    spec: target.spec.clone(),
                    known: Some((row.name.clone(), target.version.clone())),
                });
            }
            _ => Self::bundle_review(code, row)?,
        };
        self.confirm(review.label, review.values, review.action);
        None
    }

    fn entry_review(code: KeyCode, row: &api::Entry) -> Option<Review> {
        if code != KeyCode::Char(' ') || !row.writable() {
            return None;
        }
        Some(Review {
            label: toggle_label(!row.enabled),
            values: vec![row.module_name.clone(), row.entry_id.clone()],
            action: api::Action::ToggleEntry {
                id: row.entry_id.clone(),
                patch: row.patch_id.as_ref()?.clone(),
                enabled: !row.enabled,
            },
        })
    }

    fn bundle_review(code: KeyCode, row: &api::Bundle) -> Option<Review> {
        if row.read_only_reason.is_some() {
            return None;
        }
        let name = row.name.clone();
        let version = row.version.clone();
        let (label, action) = match code {
            KeyCode::Char(' ') if row.usable() => (
                toggle_label(!row.enabled),
                api::Action::ToggleBundle {
                    name,
                    version,
                    enabled: !row.enabled,
                },
            ),
            KeyCode::Char('d' | 'D') if row.removable => (
                "tui.dsh_plugin_confirm_remove",
                api::Action::Remove {
                    name,
                    version,
                    installed: row.installed,
                },
            ),
            _ => return None,
        };
        Some(Review {
            label,
            action,
            values: vec![row.name.clone(), row.version.clone().unwrap_or_default()],
        })
    }

    fn update_review(&self) -> Option<Review> {
        let Mode::Versions {
            name,
            installed,
            registry,
            versions,
        } = &self.mode
        else {
            return None;
        };
        let target = versions.get(self.selected)?;
        if !target.bundle || target.incompatible.is_some() {
            return None;
        }
        let mut values = vec![name.clone(), format!("{installed} → {}", target.version)];
        values.extend(target.deprecated.clone());
        values.extend(registry.clone());
        Some(Review {
            label: "tui.dsh_plugin_confirm_update",
            values,
            action: api::Action::Update {
                name: name.clone(),
                from: installed.clone(),
                target: target.version.clone(),
                registry: registry.clone(),
                request: uuid::Uuid::new_v4().to_string(),
            },
        })
    }
}

fn toggle_label(enable: bool) -> &'static str {
    if enable {
        "tui.dsh_plugin_confirm_enable"
    } else {
        "tui.dsh_plugin_confirm_disable"
    }
}

impl DshState {
    fn request_plugin_manager(&mut self, action: api::Action) {
        let Some(panel) = &mut self.plugin_manager else {
            return;
        };
        let cancellation = matches!(action, api::Action::CancelInstall(_));
        if !cancellation {
            self.plugin_request = self.plugin_request.wrapping_add(1);
            panel.request = self.plugin_request;
            panel.pending = true;
            panel.notice.clear();
            panel.install = match &action {
                api::Action::Install { request, .. } => Some(Installation {
                    id: request.clone(),
                    cancelling: false,
                    can_cancel: true,
                    status: None,
                }),
                _ => None,
            };
        }
        let request = panel.request;
        let generation = self.generation;
        let client = self.client.clone();
        let events = self.events.clone();
        std::thread::spawn(move || {
            let result = action.execute(&client);
            let _ = events.send(DshEvent::Reply(TaskReply::PluginManager {
                generation,
                request,
                cancellation,
                result,
            }));
        });
    }
}

impl App {
    pub(super) fn open_dsh_plugin_manager(&mut self) {
        let Some(dsh) = self.dsh.as_mut().filter(|dsh| dsh.connected) else {
            self.flash_message(UiMessage::new("tui.dsh_connecting"));
            return;
        };
        if let Some(panel) = dsh
            .plugin_manager
            .as_mut()
            .filter(|panel| panel.pending || !panel.notice.is_empty())
        {
            panel.visible = true;
        } else {
            dsh.plugin_manager = Some(Panel::default());
            dsh.request_plugin_manager(api::Action::Load);
        }
    }

    pub(in crate::tui) fn dsh_plugin_manager_open(&self) -> bool {
        self.dsh
            .as_ref()
            .and_then(|dsh| dsh.plugin_manager.as_ref())
            .is_some_and(|panel| panel.visible)
    }

    pub(super) fn dsh_plugin_manager_reply(
        &mut self,
        generation: u64,
        request: u64,
        cancellation: bool,
        result: Result<api::Reply, DshApiError>,
    ) {
        if let Some(panel) = self
            .dsh
            .as_mut()
            .filter(|dsh| dsh.connected && dsh.generation == generation)
            .and_then(|dsh| dsh.plugin_manager.as_mut())
            .filter(|panel| panel.pending && panel.request == request)
        {
            if cancellation {
                panel.accept_cancellation(result);
            } else {
                panel.accept(result, self.locale);
            }
        }
    }

    pub(in crate::tui) fn dsh_plugin_manager_key(&mut self, key: KeyEvent) -> bool {
        let Some(dsh) = &mut self.dsh else {
            return false;
        };
        let Some(panel) = dsh.plugin_manager.as_mut().filter(|panel| panel.visible) else {
            return false;
        };
        if let Some(action) = panel.key(key, self.locale) {
            dsh.request_plugin_manager(action);
        }
        true
    }

    pub(in crate::tui) fn paste_dsh_plugin_manager(&mut self, text: &str) {
        if let Some(panel) = self
            .dsh
            .as_mut()
            .and_then(|dsh| dsh.plugin_manager.as_mut())
            .filter(|panel| panel.visible && !panel.pending)
            && let Mode::Spec(spec) = &mut panel.mode
        {
            for ch in text.trim().chars().filter(|ch| !ch.is_control()) {
                if spec.len() + ch.len_utf8() > 2048 {
                    break;
                }
                spec.push(ch);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plugin_manager_can_cancel_only_its_active_installation() {
        let locale = LocaleContext::default();
        let mut panel = Panel {
            pending: true,
            install: Some(Installation {
                id: "fixture-install".into(),
                cancelling: false,
                can_cancel: true,
                status: None,
            }),
            ..Panel::default()
        };
        assert!(matches!(
            panel.key(KeyCode::Char('c').into(), locale),
            Some(api::Action::CancelInstall(id)) if id == "fixture-install"
        ));
        assert!(panel.key(KeyCode::Char('c').into(), locale).is_none());
        assert!(panel.pending, "cancelling must retain the original request");
        panel.accept_cancellation(Ok(api::Reply::Cancellation(api::Cancellation::NotRunning)));
        assert!(matches!(
            panel.key(KeyCode::Char('c').into(), locale),
            Some(api::Action::CancelInstall(id)) if id == "fixture-install"
        ));
        panel.accept_cancellation(Ok(api::Reply::Cancellation(api::Cancellation::TooLate)));
        assert!(panel.key(KeyCode::Char('c').into(), locale).is_none());
        assert!(panel.pending, "too late must wait for the original result");
        panel.accept(
            Ok(api::Reply::Loaded(api::Catalog {
                bundles: vec![],
                entries: vec![],
            })),
            locale,
        );
        assert!(panel.install.is_none());
        assert!(!panel.pending);
    }

    #[test]
    fn plugin_manager_checks_confirmation_and_keeps_it_inert_during_request() {
        let locale = LocaleContext::default();
        let mut panel = Panel::default();
        panel.confirm(
            "tui.dsh_plugin_confirm_enable",
            vec![],
            api::Action::ToggleBundle {
                name: "fixture".into(),
                version: Some("1.0.0".into()),
                enabled: true,
            },
        );
        panel.pending = true;
        assert!(panel.key(KeyCode::Enter.into(), locale).is_none());
        assert!(matches!(panel.mode, Mode::Confirm(_)));
        panel.pending = false;
        assert!(matches!(
            panel.key(KeyCode::Enter.into(), locale),
            Some(api::Action::ToggleBundle { enabled: true, .. })
        ));
        assert!(panel.key(KeyCode::Enter.into(), locale).is_none());
    }

    #[test]
    fn plugin_manager_protected_entries_can_be_read_but_never_changed() {
        let row = serde_json::from_value(serde_json::json!({
            "entryId": "fixture",
            "moduleName": "<protected>",
            "enabled": true,
            "fiberPhase": "active",
            "readOnlyReason": "management-required"
        }))
        .unwrap();
        assert!(Panel::entry_review(KeyCode::Char(' '), &row).is_none());
    }
}
