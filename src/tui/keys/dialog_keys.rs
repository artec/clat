//! Modal input ownership. A consumed key never reaches the composer.
use super::*;

impl App {
    pub(super) fn handle_modal_key(&mut self, key: KeyEvent) -> bool {
        use crate::tui::shortcuts_bar::Surface;

        match self.modal_shortcut_surface() {
            Some(Surface::Approval) if self.dsh_approval_open() => {
                self.handle_dsh_approval_key(key)
            }
            Some(Surface::Approval) => return self.handle_permission_dialog_key(key),
            Some(Surface::Question) => {
                if key.code == KeyCode::Esc
                    && key.modifiers.is_empty()
                    && (self.pending_ask_user.as_ref().is_none_or(|pending| {
                        pending.custom.is_none() || pending.question.options.is_empty()
                    }))
                    && self.hide_dsh_question()
                {
                    return true;
                }
                if self.pending_ask_user.as_ref().is_some_and(|pending| {
                    pending.plan_review.is_some() && pending.custom.is_none()
                }) {
                    self.handle_plan_review_key(key);
                } else {
                    self.handle_ask_dialog_key(key);
                }
            }
            Some(Surface::Theme) => return self.theme_key(key),
            Some(Surface::Settings) => return self.handle_settings_key(key),
            Some(Surface::DshSettings) => return self.dsh_settings_key(key),
            Some(Surface::DshMcp) => return self.dsh_mcp_key(key),
            Some(Surface::DshJobs) => return self.dsh_jobs_key(key),
            Some(Surface::DshSchedule) => return self.dsh_schedule_key(key),
            Some(Surface::DshPluginManager) => return self.dsh_plugin_manager_key(key),
            Some(Surface::Plugin) => return self.plugin_key(key),
            Some(Surface::Palette) => return self.handle_command_palette_key(key),
            Some(Surface::Info) => {
                return self.history_key(key) || self.handle_info_dialog_key(key);
            }
            Some(Surface::PermissionMode) => self.handle_permission_picker_key(key),
            Some(Surface::Rename) => self.handle_rename_dialog_key(key),
            Some(Surface::Session) => {
                if let Some(picker) = self.session_picker.as_mut() {
                    let action = picker.handle_key(key);
                    self.apply_resume_action(action);
                }
            }
            Some(Surface::ModelPicker) => {
                if let Some(picker) = self.picker.as_mut() {
                    let action = picker.handle_key(key);
                    self.apply_picker_action(action);
                }
            }
            Some(Surface::ModelEditor) => {
                if let Some(editor) = &mut self.editor {
                    let action = editor.handle_key(key);
                    self.apply_editor_action(action);
                }
            }
            _ => return false,
        }
        true
    }

    fn handle_permission_picker_key(&mut self, key: KeyEvent) {
        // Another client may have downgraded since our snapshot. Always
        // require full-access confirmation on a host-attached client.
        let current = if self.native.is_some() {
            PermissionMode::ReadOnly
        } else {
            self.current_permission_mode()
        };
        if let Some(picker) = self.permission_picker.as_mut() {
            let action = picker.handle_key(key, current);
            self.apply_permission_picker_action(action);
        }
    }

    fn handle_info_dialog_key(&mut self, key: KeyEvent) -> bool {
        // 信息弹窗（/help、/mcp）独占按键：Esc/Enter 关闭，↑/↓ 逐行、
        // PgUp/PgDn 翻页（步长＝绘制期记录的可视行数；钳制在最大滚
        // 动位）；/mcp 额外接受 `r` 重取状态。
        if self.info_dialog.is_some() {
            let max = self.info_scroll_max;
            let page = self.info_page.max(1);
            let is_mcp = self.info_dialog_refreshable();
            let mut close = false;
            let mut refresh = false;
            if let Some(dialog) = self.info_dialog.as_mut() {
                match key.code {
                    KeyCode::Esc | KeyCode::Enter => close = true,
                    KeyCode::Char('r') | KeyCode::Char('R') if is_mcp => refresh = true,
                    KeyCode::Up => dialog.offset = dialog.offset.saturating_sub(1),
                    KeyCode::Down => dialog.offset = (dialog.offset + 1).min(max),
                    KeyCode::PageUp => dialog.offset = dialog.offset.saturating_sub(page),
                    KeyCode::PageDown => dialog.offset = (dialog.offset + page).min(max),
                    _ => {}
                }
            }
            if close {
                self.info_dialog = None;
            }
            if refresh {
                self.refresh_mcp_view();
            }
            return true;
        }

        false
    }

    fn handle_permission_dialog_key(&mut self, key: KeyEvent) -> bool {
        let Some(in_reject_mode) = self
            .pending_permission
            .as_ref()
            .map(|p| p.reject_input.is_some())
        else {
            return false;
        };
        if in_reject_mode {
            self.handle_permission_reject_input_key(key);
            return true;
        }
        if self.bindings.matches(keymap::Action::ApprovalLayout, key) {
            if let Some(pending) = self.pending_permission.as_mut() {
                pending.fullscreen = !pending.fullscreen;
                pending.argument_scroll = 0;
                pending.reviewed_through = 0;
                pending.reviewed_to_end = false;
                pending.review_width = None;
            }
            return true;
        }
        let plain = !key
            .modifiers
            .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT | KeyModifiers::SUPER);
        if plain
            && self
                .bindings
                .matches_code(keymap::Action::ApprovalReason, key.code)
            && self
                .pending_permission
                .as_ref()
                .is_some_and(|p| p.allow_reject_reason)
        {
            if let Some(pending) = self.pending_permission.as_mut() {
                pending.reject_input = Some(InputBuffer::default());
            }
            return true;
        }
        self.handle_permission_review_and_decision_key(key, plain);
        true
    }

    fn handle_permission_reject_input_key(&mut self, key: KeyEvent) {
        let mut submit_reason: Option<String> = None;
        if let Some(pending) = self.pending_permission.as_mut()
            && let Some(buffer) = pending.reject_input.as_mut()
        {
            match key.code {
                code if self
                    .bindings
                    .matches_code(keymap::Action::ApprovalCloseReason, code) =>
                {
                    pending.reject_input = None;
                }
                code if self
                    .bindings
                    .matches_code(keymap::Action::ApprovalSubmitReason, code) =>
                {
                    let trimmed = buffer.take().trim().to_owned();
                    submit_reason = Some(if trimmed.is_empty() {
                        "denied by user".into()
                    } else {
                        trimmed
                    });
                }
                _ if crate::tui::keys::apply_buffer_edit_key(buffer, key) => {}
                KeyCode::Char(ch)
                    if !key
                        .modifiers
                        .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
                {
                    buffer.insert_char(ch);
                }
                _ => {}
            }
        }
        if let Some(reason) = submit_reason {
            self.commit_permission_decision(false, None, Some(reason));
        }
    }

    fn handle_permission_review_and_decision_key(&mut self, key: KeyEvent, plain: bool) {
        let requested_allow = match key.code {
            KeyCode::Char(_) => {
                plain
                    && self
                        .bindings
                        .matches_code(keymap::Action::ApprovalAllow, key.code)
            }
            KeyCode::Enter => self.bindings.matches(keymap::Action::ApprovalAllow, key),
            _ => false,
        };
        let deny = (key.code == KeyCode::Esc || plain)
            && self
                .bindings
                .matches_code(keymap::Action::ApprovalReject, key.code);
        let escalate_write = plain && matches!(key.code, KeyCode::Char('w') | KeyCode::Char('W'));
        let escalate_full = plain && matches!(key.code, KeyCode::Char('f') | KeyCode::Char('F'));
        let next_page = self
            .bindings
            .matches_code(keymap::Action::ApprovalContinue, key.code);
        let mut blocked_allow = false;
        let mut allow = false;
        let mut escalation: Option<PermissionMode> = None;
        if let Some(pending) = self.pending_permission.as_mut() {
            scroll_permission_arguments(pending, key.code, next_page);
            let can_allow = pending.can_allow();
            if requested_allow {
                allow = can_allow;
                blocked_allow = !allow;
            }
            if escalate_write || escalate_full {
                if can_allow {
                    if escalate_write && pending.escalations.contains(&PermissionMode::ProjectWrite)
                    {
                        escalation = Some(PermissionMode::ProjectWrite);
                    } else if escalate_full
                        && pending.escalations.contains(&PermissionMode::FullAccess)
                    {
                        escalation = Some(PermissionMode::FullAccess);
                    }
                } else {
                    blocked_allow = true;
                }
            }
        }
        if allow || deny || escalation.is_some() {
            self.commit_permission_decision(allow, escalation, None);
        }
        if blocked_allow {
            self.flash_message(UiMessage::new("tui.permission_review"));
        }
    }

    fn commit_permission_decision(
        &mut self,
        allow: bool,
        escalation: Option<PermissionMode>,
        deny_reason: Option<String>,
    ) {
        let Some(pending) = self.pending_permission.take() else {
            return;
        };
        let mut persist_warning = None;
        if let Some(mode) = escalation
            && let Some(application) = &self.application
            && let Err(error) = application.set_permission_mode(mode)
        {
            persist_warning = Some(error.to_string());
        }
        let decision = if allow || escalation.is_some() {
            PermissionDecision::Allow
        } else {
            PermissionDecision::Deny {
                reason: deny_reason.unwrap_or_else(|| "denied by user".into()),
            }
        };
        let _ = pending.decision_tx.send(decision);
        self.advance_permission_queue();
        if let Some(mode) = escalation {
            match persist_warning {
                Some(error) => self.flash_message(
                    UiMessage::new(
                        "tui.message_permission_mode_value_call_allowed_not_saved_to_this_session_value",
                    )
                    .arg("mode", mode.to_string())
                    .arg("error", error),
                ),
                None => self.flash_message(
                    UiMessage::new("tui.message_permission_mode_value_call_allowed")
                        .arg("mode", mode.to_string()),
                ),
            }
        } else if allow {
            self.flash_message(UiMessage::new("tui.permission_granted"));
        } else {
            self.flash_message(UiMessage::new("tui.permission_denied_model"));
        }
    }
}

fn scroll_permission_arguments(pending: &mut PendingPermission, code: KeyCode, next_page: bool) {
    let max_scroll = pending
        .argument_line_count
        .saturating_sub(pending.argument_page_size.max(1));
    match code {
        KeyCode::Down => {
            pending.argument_scroll = pending.argument_scroll.saturating_add(1).min(max_scroll);
        }
        KeyCode::Up => pending.argument_scroll = pending.argument_scroll.saturating_sub(1),
        _ if next_page => {
            pending.argument_scroll = pending
                .argument_scroll
                .saturating_add(pending.argument_page_size.max(1))
                .min(max_scroll);
        }
        KeyCode::PageUp => {
            pending.argument_scroll = pending
                .argument_scroll
                .saturating_sub(pending.argument_page_size.max(1));
        }
        KeyCode::End => pending.argument_scroll = max_scroll,
        KeyCode::Home => pending.argument_scroll = 0,
        _ => {}
    }
}
