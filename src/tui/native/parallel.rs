//! Client-local navigation. Retain the exact routes from the displayed list.
use super::*;

pub(in crate::tui) enum Action {
    Open(Box<HostClient>),
    List(Vec<(String, String, &'static str)>),
}

pub(super) fn project_command(text: &str) -> bool {
    const SCOPED_PREFIX: &[&str] = &["/compact", "/perm", "/permission"];
    const SCOPED_EXACT: &[&str] = &["/cancel", "/reconnect", "/licenses"];
    if !text.starts_with('/') || HostClient::is_detach_command(text) {
        return false;
    }
    let cmd = text.split_whitespace().next().unwrap_or("");
    // 子路由允许带参数的压缩与权限切换，其余项目级斜杠命令留在主会话执行。
    !SCOPED_PREFIX.contains(&cmd) && !SCOPED_EXACT.contains(&text)
}

pub(super) fn asks_confirmation(
    event: &NativeEvent,
    epoch: u64,
    selection: u64,
    owner: &Option<SessionId>,
) -> bool {
    matches!(event,NativeEvent::SharedSubmitted{epoch:e,selection:s,owner:id,prepared:Some(_),result:Err(err),..}
        if *e==epoch && *s==selection && id==owner && !err.committed() &&
        err.presentation.as_ref().is_some_and(|m|m.key=="session.shared_directory"))
}

impl App {
    /// 清理因重连或选择变更而过期的共享目录待确认项，释放挂起状态避免锁死输入。
    pub(super) fn discard_stale_directory_confirm(&mut self) {
        let expired = self
            .native
            .as_ref()
            .and_then(|n| n.directory_confirm.as_deref().map(|e| (n, e)))
            .is_some_and(|(n, e)| !asks_confirmation(e, n.epoch, n.selection, &self.session_id));
        if expired
            && let Some(pending) = self
                .native
                .as_mut()
                .and_then(|n| n.directory_confirm.take())
        {
            self.finish_dialog_event(*pending);
        }
    }

    pub(super) fn directory_command(&mut self, text: &str) -> bool {
        self.discard_stale_directory_confirm();
        let Some(native) = &mut self.native else {
            return false;
        };
        if native.directory_confirm.is_none() {
            return false;
        }
        if !matches!(text, "/parallel confirm" | "/parallel cancel" | "/cancel") {
            if HostClient::is_detach_command(text) {
                return false;
            }
            self.input.insert_str(text);
            self.flash_message(UiMessage::new("mc.confirm_send"));
            return true;
        }
        let mut pending = *native.directory_confirm.take().expect("pending prompt");
        let valid = native.online
            && asks_confirmation(&pending, native.epoch, native.selection, &self.session_id);
        if text != "/parallel confirm" || !valid || self.event_sender.is_none() {
            self.finish_dialog_event(pending);
            return true;
        }
        let ui = self.event_sender.clone().expect("sender");
        let client = native.client.clone();
        thread::spawn(move || {
            if let NativeEvent::SharedSubmitted {
                prepared: Some(prepared),
                result,
                ..
            } = &mut pending
            {
                *result = client.confirm_shared_directory(prepared);
            }
            let _ = ui.send(UiEvent::Native(pending));
        });
        true
    }
}

fn status(row: &Value) -> &'static str {
    if row["approval_pending"] == true {
        "mc.approval"
    } else if row["question_pending"] == true {
        "mc.question"
    } else if row["active_run"].is_object() {
        "mc.running"
    } else {
        "mc.idle"
    }
}

fn fetch(client: &HostClient, arg: &str, selected: Option<String>) -> Result<Action, String> {
    let parent = client.workspace_client();
    let open = |c| Ok(Action::Open(Box::new(c)));
    match arg {
        "new" => open(parent.open_session_route(None)?),
        "main" => open(parent),
        "" => {
            let reply = parent.call("session.routes", &json!({}))?;
            let sessions = parent.sessions()?;
            let mut rows = vec![];
            for row in reply["routes"].as_array().ok_or("invalid route list")? {
                let route = row["route_id"].as_str().ok_or("missing session route")?;
                let title = sessions
                    .iter()
                    .find(|s| Some(s.id.as_str()) == row["session_id"].as_str())
                    .and_then(|s| s.title.clone())
                    .unwrap_or_default();
                rows.push((route.to_owned(), title, status(row)));
            }
            Ok(Action::List(rows))
        }
        _ => {
            let client = parent.with_session_route(&selected.ok_or("inactive session route")?)?;
            client.call("session.info", &json!({}))?;
            open(client)
        }
    }
}

impl App {
    pub(super) fn parallel_command(&mut self, text: &str) -> bool {
        let Some(arg) = text
            .strip_prefix("/parallel")
            .filter(|s| s.is_empty() || s.starts_with(' '))
        else {
            return false;
        };
        let Some(native) = &mut self.native else {
            return false;
        };
        let Some(ui) = self.event_sender.clone() else {
            return true;
        };
        let arg = arg.trim().to_owned();
        let selected = arg
            .parse::<usize>()
            .ok()
            .and_then(|n| n.checked_sub(1))
            .and_then(|i| native.parallel_routes.get(i))
            .cloned();
        if !matches!(arg.as_str(), "" | "new" | "main") && selected.is_none() {
            self.flash_message(UiMessage::new("mc.parallel_help"));
            return true;
        }
        native.info_request += 1;
        let (epoch, selection, request, client) = (
            native.epoch,
            native.selection,
            native.info_request,
            native.client.clone(),
        );
        thread::spawn(move || {
            let result = fetch(&client, &arg, selected);
            let _ = ui.send(UiEvent::Native(NativeEvent::Parallel(
                epoch, selection, request, result,
            )));
        });
        true
    }

    pub(super) fn parallel_reply(
        &mut self,
        epoch: u64,
        selection: u64,
        request: u64,
        result: Result<Action, String>,
    ) {
        let Some(native) = &mut self.native else {
            return;
        };
        if (native.epoch, native.selection, native.info_request) != (epoch, selection, request) {
            return;
        }
        match result {
            Err(error) => self.flash_message(
                UiMessage::new("tui.message_failed_to_resume_value").arg("error", error),
            ),
            Ok(Action::Open(client)) => {
                if native.has_worktree_handoff_inflight()
                    || self.clipboard_image_pending
                    || !self.pending_native_steering.is_empty()
                    || self.pending_permission.is_some()
                    || self.pending_ask_user.is_some()
                {
                    self.flash_message(UiMessage::new("worktree.handoff_busy"));
                    return;
                }
                self.switch_attached_client(*client);
            }
            Ok(Action::List(rows)) => {
                native.parallel_routes.clear();
                let mut lines = vec![self.locale.text("mc.parallel_help").to_owned()];
                for (route, title, state) in rows {
                    native.parallel_routes.push(route);
                    let name = if title.is_empty() {
                        self.locale.text("web.untitled_session")
                    } else {
                        &title
                    };
                    lines.push(format!(
                        "{}  {} · {}",
                        native.parallel_routes.len(),
                        name,
                        self.locale.text(state)
                    ));
                }
                self.info_dialog = Some(InfoDialog::new(InfoDialogKind::Remote));
                self.content_view = Some(ContentView::Remote {
                    title: "/parallel",
                    text: clat_core::client_ports::presentation::PresentedText {
                        raw: lines.join("\n"),
                        presentation: None,
                    },
                });
            }
        }
    }
}

#[cfg(test)]
#[test]
fn parallel_session_attention_precedes_running() {
    let mut item =
        json!({"active_run":{"turn_target":"a:1"},"approval_pending":true,"question_pending":true});
    assert_eq!(status(&item), "mc.approval");
    item["approval_pending"] = json!(false);
    assert_eq!(status(&item), "mc.question");
    item["question_pending"] = json!(false);
    assert_eq!(status(&item), "mc.running");
}

#[cfg(test)]
#[test]
fn parallel_session_shared_confirmation_bound_to_owner_selection_and_epoch() {
    let client = HostClient::fixture_for_frontend_tests(&std::env::temp_dir());
    let owner = Some(SessionId::new("one"));
    let mut error = HostCallError::from("shared");
    error.presentation = Some(Box::new(UiMessage::new("session.shared_directory")));
    let event = NativeEvent::SharedSubmitted {
        epoch: 2,
        selection: 4,
        owner: owner.clone(),
        ids: vec![],
        text: "text".into(),
        images: vec![],
        next_step: false,
        prepared: Some(
            client
                .prepare_shared_message("text", &[], false, 4, &[])
                .unwrap(),
        ),
        result: Err(error),
    };
    assert!(asks_confirmation(&event, 2, 4, &owner));
    assert!(!asks_confirmation(&event, 2, 5, &owner));
    assert!(!asks_confirmation(&event, 1, 4, &owner));
    assert!(!asks_confirmation(&event, 2, 4, &None));
}

#[cfg(test)]
#[test]
fn parallel_session_project_commands_cannot_escape_the_attached_route() {
    for command in [
        "/worktree",
        "/plugins",
        "/mcp list",
        "/resume other",
        "/new",
    ] {
        assert!(project_command(command));
    }
    for command in [
        "/exit",
        "/cancel",
        "/compact",
        "/compact focus on bugs",
        "/perm read-only",
        "/permission project-write",
        "/reconnect",
        "text",
    ] {
        assert!(!project_command(command));
    }
}

#[cfg(test)]
#[test]
fn parallel_session_stale_directory_confirmation_clears_on_reconnect_or_selection_change() {
    let (storage, project) = crate::test_support::roots("parallel-stale-confirm");
    std::fs::create_dir_all(&storage).unwrap();
    std::fs::create_dir_all(&project).unwrap();
    let client = HostClient::fixture_for_frontend_tests(&storage);
    let mut app = App::open_native(Project::new(&project), client.clone()).unwrap();
    let native = app.native.as_mut().unwrap();
    let (epoch, selection) = (native.epoch, native.selection);
    let mut error = HostCallError::from("shared");
    error.presentation = Some(Box::new(UiMessage::new("session.shared_directory")));
    native.pending = Some("draft".to_owned());
    app.handle_native_event(NativeEvent::SharedSubmitted {
        epoch,
        selection,
        owner: app.session_id.clone(),
        ids: vec![],
        text: "draft".to_owned(),
        images: vec![],
        next_step: false,
        prepared: Some(
            client
                .prepare_shared_message("draft", &[], false, selection, &[])
                .unwrap(),
        ),
        result: Err(error),
    });
    assert!(app.native.as_ref().unwrap().directory_confirm.is_some());
    // 模拟重连或切换导致代次前移，新输入不得被过期确认劫持且须释放 pending 锁。
    app.native.as_mut().unwrap().epoch += 1;
    assert!(!app.directory_command("fresh message"));
    assert!(app.native.as_ref().unwrap().directory_confirm.is_none());
    assert_eq!(app.input.take(), "draft");
    drop(app);
    crate::test_support::cleanup_tree(&project);
    crate::test_support::cleanup_tree(&storage);
}

#[cfg(test)]
#[test]
fn parallel_session_list_selection_ignores_stale_and_busy_navigation() {
    let (storage, project) = crate::test_support::roots("parallel-navigation");
    std::fs::create_dir_all(&storage).unwrap();
    std::fs::create_dir_all(&project).unwrap();
    let client = HostClient::fixture_for_frontend_tests(&storage);
    let mut app = App::open_native(Project::new(&project), client.clone()).unwrap();
    let (tx, _rx) = std::sync::mpsc::sync_channel(2);
    app.event_sender = Some(tx);
    let native = app.native.as_mut().unwrap();
    let (epoch, selection, request) = (native.epoch, native.selection, native.info_request);
    let list = || {
        Ok(Action::List(vec![(
            "first".into(),
            "title".into(),
            "mc.idle",
        )]))
    };
    app.parallel_reply(epoch, selection, request + 1, list());
    assert!(app.native.as_ref().unwrap().parallel_routes.is_empty());
    app.parallel_reply(epoch, selection, request, list());
    assert_eq!(app.native.as_ref().unwrap().parallel_routes, ["first"]);
    assert!(app.parallel_command("/parallel 2"));
    assert_eq!(app.native.as_ref().unwrap().info_request, request);
    assert!(!app.parallel_command("/parallelbad"));
    let mut error = HostCallError::from("shared");
    error.presentation = Some(Box::new(UiMessage::new("session.shared_directory")));
    app.native.as_mut().unwrap().pending = Some("preserved".to_owned());
    app.handle_native_event(NativeEvent::SharedSubmitted {
        epoch,
        selection,
        owner: app.session_id.clone(),
        ids: vec![],
        text: "preserved".to_owned(),
        images: vec![],
        next_step: false,
        prepared: Some(
            client
                .prepare_shared_message("preserved", &[], false, selection, &[])
                .unwrap(),
        ),
        result: Err(error),
    });
    assert!(app.native.as_ref().unwrap().directory_confirm.is_some());
    assert!(app.native_local_command("/parallel cancel"));
    assert!(app.native.as_ref().unwrap().directory_confirm.is_none());
    assert_eq!(app.input.take(), "preserved");
    app.clipboard_image_pending = true;
    let child = client
        .with_session_route("aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa")
        .unwrap();
    app.parallel_reply(epoch, selection, request, Ok(Action::Open(Box::new(child))));
    assert!(
        app.native
            .as_ref()
            .unwrap()
            .client
            .session_route_id()
            .is_none()
    );
    drop(app);
    crate::test_support::cleanup_tree(&project);
    crate::test_support::cleanup_tree(&storage);
}
