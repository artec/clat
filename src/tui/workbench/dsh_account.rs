use super::*;
use crate::dsh::{account, client::DshApiError};

#[derive(Default)]
pub(in crate::tui) struct State {
    snapshot: Option<account::State>,
    balance: Option<account::Balance>,
    watch_revision: u64,
    request: u64,
    request_revision: u64,
    loading: bool,
    needs_refresh: bool,
    failed: bool,
    sign_out: bool,
    running_tasks: bool,
}

impl App {
    pub(super) fn open_dsh_usage(&mut self) {
        if let Some(view) = self.workbench.as_mut() {
            view.view = View::DshUsage;
        }
    }

    pub(super) fn dsh_usage_account_summary(&self) -> Option<&'static str> {
        let state = self.dsh.as_ref()?.account.snapshot.as_ref()?;
        Some(self.locale.text(if state.status == "credential-stored" {
            "tui.dsh_account_signed_in"
        } else {
            "tui.dsh_account_signed_out"
        }))
    }

    pub(in crate::tui) fn open_dsh_account(&mut self) {
        if let Some(dsh) = self.dsh.as_mut() {
            dsh.account.sign_out = false;
        }
        self.select_workbench_tab(tabs::DSH_USAGE);
        if let Some(view) = self
            .workbench
            .as_mut()
            .filter(|view| matches!(view.view, View::DshUsage | View::DshAccount))
        {
            view.view = View::DshAccount;
            view.offset.set(0);
            self.send_dsh_account(account::Action::Refresh);
        }
    }

    fn send_dsh_account(&mut self, action: account::Action) {
        let Some(dsh) = self.dsh.as_mut().filter(|dsh| dsh.connected) else {
            self.flash_message(UiMessage::new("tui.dsh_connecting"));
            return;
        };
        let state = &mut dsh.account;
        if state.loading {
            return;
        }
        state.request = state.request.wrapping_add(1);
        state.request_revision = state.watch_revision;
        state.loading = true;
        state.failed = false;
        state.running_tasks = false;
        let request = state.request;
        dsh.request_account(request, self.locale.locale.id(), action);
    }

    pub(in crate::tui) fn dsh_account_frame(&mut self, snapshot: account::State) {
        let Some(dsh) = self.dsh.as_mut() else { return };
        let state = &mut dsh.account;
        if state.snapshot.as_ref() == Some(&snapshot) {
            return;
        }
        let signed_in = snapshot.status == "credential-stored";
        let changed = state
            .snapshot
            .as_ref()
            .is_none_or(|last| last.status != snapshot.status);
        state.watch_revision = state.watch_revision.wrapping_add(1);
        state.snapshot = Some(snapshot);
        if changed {
            state.balance = None;
        }
        if changed
            && signed_in
            && self
                .workbench
                .as_ref()
                .is_some_and(|view| view.view == View::DshAccount)
        {
            if state.loading {
                state.needs_refresh = true;
            } else {
                self.send_dsh_account(account::Action::Refresh);
            }
        }
    }

    pub(in crate::tui) fn dsh_account_reply(
        &mut self,
        generation: u64,
        request: u64,
        result: Result<account::Reply, DshApiError>,
    ) {
        let Some(dsh) = self
            .dsh
            .as_mut()
            .filter(|dsh| dsh.generation == generation && dsh.account.request == request)
        else {
            return;
        };
        let state = &mut dsh.account;
        state.loading = false;
        match result {
            Ok(reply) if state.request_revision == state.watch_revision => {
                state.snapshot = Some(reply.state);
                state.balance = reply.balance;
            }
            Ok(_) => {}
            Err(error) if error.code == "account-tasks-running" => state.running_tasks = true,
            Err(_) => state.failed = true,
        }
        if std::mem::take(&mut state.needs_refresh) {
            self.send_dsh_account(account::Action::Refresh);
        }
    }

    pub(super) fn handle_dsh_account_key(&mut self, key: KeyEvent) -> bool {
        if !self
            .workbench
            .as_ref()
            .is_some_and(|view| view.view == View::DshAccount)
        {
            return false;
        }
        let Some(dsh) = self.dsh.as_mut() else {
            return false;
        };
        if dsh.account.sign_out {
            dsh.account.sign_out = false;
            if matches!(key.code, KeyCode::Enter | KeyCode::Char('y' | 'Y')) {
                self.send_dsh_account(account::Action::SignOut);
            }
            return true;
        }
        let current = dsh.account.snapshot.as_ref();
        let attempt = current.and_then(|state| state.attempt.as_ref());
        let action = match key.code {
            KeyCode::Char('r' | 'R') => account::Action::Refresh,
            KeyCode::Char('l' | 'L')
                if current.is_some_and(|state| state.status == "signed-out") =>
            {
                account::Action::SignIn { port: dsh.port() }
            }
            KeyCode::Char('s' | 'S')
                if current.is_some_and(|state| state.status == "credential-stored") =>
            {
                dsh.account.sign_out = true;
                return true;
            }
            KeyCode::Char('c' | 'C')
                if let Some(attempt) = attempt.filter(|attempt| pending(&attempt.phase)) =>
            {
                account::Action::Cancel {
                    id: attempt.id.clone(),
                }
            }
            KeyCode::Char('o' | 'O')
                if let Some(url) = attempt
                    .filter(|attempt| attempt.phase == "waiting-browser")
                    .and_then(|attempt| attempt.authorize_url.as_deref()) =>
            {
                if !url.starts_with("https://") || !crate::host::open_link(url) {
                    self.flash_message(UiMessage::new("tui.dsh_account_browser_failed"));
                }
                return true;
            }
            _ => return false,
        };
        self.send_dsh_account(action);
        true
    }

    pub(super) fn dsh_account_lines(&self) -> Vec<Line<'static>> {
        let Some(dsh) = self.dsh.as_ref() else {
            return Vec::new();
        };
        let state = &dsh.account;
        let mut lines = Vec::new();
        if let Some(snapshot) = &state.snapshot {
            let signed_in = snapshot.status == "credential-stored";
            let key = if signed_in {
                "tui.dsh_account_signed_in"
            } else {
                "tui.dsh_account_signed_out"
            };
            lines.push(Line::from(self.locale.text(key)));
            if let Some(attempt) = &snapshot.attempt {
                let key = match attempt.phase.as_str() {
                    "waiting-browser" => Some("tui.dsh_account_open_browser"),
                    phase if pending(phase) => Some("tui.dsh_account_pending"),
                    "expired" | "failed" => Some("tui.dsh_account_failed"),
                    _ => None,
                };
                if let Some(key) = key {
                    lines.push(Line::from(self.locale.text(key)));
                }
            }
            if signed_in {
                self.append_account_balance(&mut lines, state);
            }
        }
        if state.failed {
            lines.push(Line::from(self.locale.text("tui.dsh_account_failed")));
        }
        if state.loading {
            lines.push(Line::from(self.locale.text("tui.workbench_loading")));
        }
        if state.running_tasks {
            lines.push(Line::from(
                self.locale.text("tui.dsh_account_tasks_running"),
            ));
        }
        lines.push(Line::default());
        let keys = if state.sign_out {
            "tui.dsh_account_sign_out_confirm"
        } else if state
            .snapshot
            .as_ref()
            .is_some_and(|snapshot| snapshot.status == "credential-stored")
        {
            "tui.dsh_account_signed_in_keys"
        } else {
            "tui.dsh_account_keys"
        };
        lines.push(Line::from(self.locale.text(keys)));
        lines
    }

    fn append_account_balance(&self, lines: &mut Vec<Line<'static>>, state: &State) {
        if let Some(account::Balance::Ready {
            value,
            bonus_wallets,
        }) = &state.balance
        {
            for (label, wallets) in [
                ("rail.wallet", value),
                ("tui.dsh_account_bonus", bonus_wallets),
            ] {
                for wallet in wallets {
                    lines.push(Line::from(format!(
                        "{}  {} {}",
                        self.locale.text(label),
                        wallet.balance,
                        wallet.currency
                    )));
                }
            }
        } else if !state.loading {
            lines.push(Line::from(self.locale.text("tui.allowance_unavailable")));
        }
    }
}

fn pending(phase: &str) -> bool {
    matches!(
        phase,
        "initializing" | "waiting-browser" | "exchanging" | "committing"
    )
}
