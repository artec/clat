use super::*;
use crate::tui::model_editor::{
    EditorAction, ModelEditor, ModelPicker, PickerAction, ProfileSave, ProfileSummary,
};

impl App {
    /// Retain retry material until `SteeringApplied` confirms that the core
    /// crossed the durable claim point. The transcript's dim pending row is
    /// presentation only and cannot reconstruct image source paths.
    pub(super) fn remember_native_steering(
        &mut self,
        prompt: String,
        attachments: Vec<std::path::PathBuf>,
    ) {
        if let Some(position) = self
            .native_steering_claim_credits
            .iter()
            .position(|claimed| claimed == &prompt)
        {
            self.native_steering_claim_credits.remove(position);
            self.release_core_staged_attachment_paths(attachments);
            return;
        }
        self.pending_native_steering
            .push_back(super::NativeSteeringDraft {
                prompt,
                attachments,
                client_id: None,
                share_owner: None,
                shares: Vec::new(),
            });
    }

    pub(super) fn remember_shared_steering(
        &mut self,
        prompt: String,
        attachments: Vec<PathBuf>,
        owner: Option<SessionId>,
        ids: Vec<String>,
        client_id: String,
    ) -> bool {
        let shares = self.share_drafts.take_sent(&owner, &ids);
        let credit = format!("id:{client_id}");
        if let Some(index) = self
            .native_steering_claim_credits
            .iter()
            .position(|value| value == &credit)
        {
            self.native_steering_claim_credits.remove(index);
            self.release_core_staged_attachment_paths(attachments);
            return false;
        }
        self.pending_native_steering
            .push_back(super::NativeSteeringDraft {
                prompt,
                attachments,
                client_id: Some(client_id),
                share_owner: owner,
                shares,
            });
        true
    }

    /// Restore one exact unclaimed draft without merging message boundaries.
    /// Additional drafts remain ordered for subsequent retries, so several
    /// individually valid eight-image messages never become one invalid one.
    pub(super) fn restore_next_recovered_steering(&mut self) -> bool {
        if !self.input.text().is_empty()
            || !self.attachments.is_empty()
            || !self.share_drafts.items(&self.session_id).is_empty()
        {
            return false;
        }
        let Some(draft) = self.recovered_native_steering.pop_front() else {
            return false;
        };
        if !draft.attachments.is_empty()
            && let Err(error) = self
                .attachments
                .add_paths(self.project.root(), draft.attachments.clone())
        {
            self.recovered_native_steering.push_front(draft);
            self.flash_message(
                UiMessage::new("tui.steering_image_unavailable")
                    .arg_message("error", error.message()),
            );
            return false;
        }
        self.input.insert_str(&draft.prompt);
        self.share_drafts.restore(draft.share_owner, draft.shares);
        let remaining = self.recovered_native_steering.len();
        self.flash_status(if remaining == 0 {
            UiMessage::new("tui.unclaimed_steering_restored_edit_or_enter_to_retry")
        } else {
            UiMessage::new("tui.steering_more_drafts").arg("count", remaining)
        });
        true
    }

    /// 写入一条瞬时提示，`STATUS_TTL` 后释放底栏。
    pub(super) fn flash_message(&mut self, message: UiMessage) {
        self.flash_status(message);
    }
    pub(super) fn flash_status(
        &mut self,
        message: impl Into<clat_core::client_ports::presentation::PresentedText>,
    ) {
        let message = message.into();
        self.status = message.render(self.locale);
        self.status_presentation = message.presentation;
        self.status_until = Some(Instant::now() + STATUS_TTL);
    }
    /// 保留 run 的真实终态，同时把它作为限时提示显示。
    pub(super) fn set_terminal_status(
        &mut self,
        message: impl Into<clat_core::client_ports::presentation::PresentedText>,
    ) {
        let message = message.into();
        self.terminal_presentation = message.presentation.clone();
        self.flash_status(message);
        self.terminal_status = Some(self.status.clone());
    }
    /// draw 前调用：释放过期提示，恢复底栏的常规内容。
    pub(super) fn expire_status(&mut self) {
        if status_expired(self.status_until, Instant::now()) {
            self.status = self
                .terminal_status
                .clone()
                .unwrap_or_else(|| self.default_status.clone());
            self.status_until = None;
            self.status_presentation = self.terminal_presentation.clone();
        }
    }

    pub(super) fn sync_monitor_status(&mut self) {
        if let Some(app) = &self.application {
            self.balance = app.monitor_status();
        }
    }

    /// 请求核心 Monitor 插件立即重新查询一次。用于配置变更与模型
    /// 运行结束（额度刚被消耗）。
    pub(super) fn refresh_balance_now(&mut self) {
        if let Some(application) = &self.application {
            application.refresh_monitor();
            self.sync_monitor_status();
        }
    }

    /// 处理 /resume 选择器的动作：确认则切换会话，取消则关闭。
    pub(super) fn apply_resume_action(&mut self, action: ResumeAction) {
        match action {
            ResumeAction::Continue => {}
            ResumeAction::SearchDsh { request, query } => self.dsh_search_sessions(request, query),
            ResumeAction::OrganizeDsh { id, operation } => self.dsh_organize(id, operation),
            ResumeAction::Organize {
                id,
                pinned,
                archived,
            } => {
                if self.share_picker.is_none() {
                    self.organize_picker_session(id, pinned, archived, false);
                }
            }
            ResumeAction::StopAndArchive { id } => {
                if self.share_picker.is_none() {
                    self.organize_picker_session(id, None, Some(true), true);
                }
            }
            ResumeAction::Delete { id } => {
                if self.share_picker.is_none() {
                    self.delete_picker_session(id);
                }
            }
            ResumeAction::Cancel => {
                self.session_picker = None;
                self.share_picker = None;
            }
            ResumeAction::OpenDsh(row) => {
                // 直接打开所选的已有会话。session/create 只用于 /new。
                self.session_picker = None;
                self.dsh_adopt_session(*row);
            }
            ResumeAction::Open(session_id) => {
                self.session_picker = None;
                if let Some(range) = self.share_picker.take() {
                    self.preview_session_share(session_id, range);
                    return;
                }
                if self.native.is_some() {
                    self.submit_native(format!("/resume {}", session_id.as_str()));
                    return;
                }
                match self.switch_session(session_id) {
                    Ok(()) => self.flash_message(UiMessage::new("tui.conversation_resumed")),
                    Err(error) => self.flash_message(
                        UiMessage::new("tui.message_failed_to_resume_value")
                            .arg("error", (error).to_string()),
                    ),
                }
            }
        }
    }

    /// 切换到指定会话（/resume 确认时）：workspace 选择 CAS → 冷恢
    /// 复目标会话（原始事件永不删除，随时可再次 resume）→ 重置视图。
    pub(super) fn switch_session(&mut self, session_id: SessionId) -> Result<(), String> {
        let window = self
            .application
            .as_mut()
            .ok_or_else(|| {
                self.locale
                    .text("tui.project_application_is_unavailable")
                    .to_owned()
            })?
            .switch_session_tail(session_id.clone(), CONVERSATION_HISTORY_PAGE_MESSAGES)
            .map_err(|error| error.to_string())?;
        let snapshot = window.snapshot;
        self.clear_followups();
        self.session_id = Some(session_id);
        self.session_title = snapshot.session_title;
        // 转录从回放重建（G2/G8）；输入历史随会话切换：恢复目标会话
        // 自己的历史（含内存中未持久化的导航状态一并重置）。
        self.conversation = self.discovery.reset_conversation(&snapshot.replay);
        self.conversation_has_more = window.has_more;
        self.conversation_history_loading = false;
        self.conversation_history_windowed = window.has_more;
        self.input = InputBuffer::new(snapshot.input_history);
        self.p1.early_abort.clear();
        self.conversation_scroll_from_bottom = 0;
        self.pinned_question = None;
        // 用量指标归属会话（TUI-L04）：恢复目标会话的 journal 统计
        // （与挂载路径同源），Cache/Context 切换即有值；路由桶同源
        // 还原（INV-C1）。
        self.session_usage = snapshot.session_usage;
        self.usage_routes = snapshot.usage_routes;
        self.last_turn_usage = snapshot.last_request_usage;
        // Drafts are session-local UI state. Never carry an unsent image into
        // a resumed conversation where its identity would be misleading.
        self.clear_attachment_draft();
        let pending_paths = self
            .pending_native_steering
            .iter()
            .chain(self.recovered_native_steering.iter())
            .flat_map(|draft| draft.attachments.iter().cloned())
            .collect::<Vec<_>>();
        self.release_core_staged_attachment_paths(pending_paths);
        self.pending_native_steering.clear();
        self.native_steering_claim_credits.clear();
        self.recovered_native_steering.clear();
        self.restore_local_followups();
        Ok(())
    }

    /// Shift+Tab：循环思考档位并随模型配置持久化（INV-D）。生效于
    /// 下一次 run（`start_run` 每次重读 `model_state`）；标题栏即时
    /// 同步（`self.config` 原地更新，重绘即见）。保存失败整体回滚，
    /// 内存与库不出现半套配置。
    pub(super) fn cycle_thinking_level(&mut self) {
        if self.native.is_some() {
            self.cycle_native_thinking();
            return;
        }
        let vendor = self.config.vendor();
        // OC-17：按完整配置阶梯（同时兼容内置预设实证表与开启自定义思考的档案）。
        if crate::config_thinking_levels(&self.config).is_empty() {
            // TC-3：Tencent Hy 思考服务端常开（标题栏 Thinking · Server）
            // ——按键如实告知不可调；其它未知端点本就无档位。
            self.flash_status(if vendor == ModelVendor::Tencent {
                self.locale
                    .text("tui.thinking_is_always_on_for_this_model_server_side")
            } else {
                self.locale
                    .text("tui.thinking_levels_apply_to_known_reasoning_vendors")
            });
            return;
        }
        // 当前生效档位：一等字段优先，其次解析 extra_body；手工编辑成
        // disabled 视为关闭，从 High 起步一键恢复。
        let current = effective_thinking_level(&self.config).unwrap_or(ThinkingLevel::High);
        let Some(next) = crate::next_thinking_level_for_config(&self.config, current) else {
            return;
        };
        let previous = self.config.clone();
        self.config.thinking_level = Some(next);
        self.config.overrides_version = Some(1);
        self.config.overrides.thinking_level = crate::Override::Set(next);
        let vendor = self.config.vendor();
        crate::apply_thinking_level_for_config(
            &mut self.config.extra_body,
            vendor,
            self.config.model_family,
            self.config.protocol,
            &self.config.model,
            next,
        );
        let saved = match self.application.as_ref() {
            Some(application) => {
                if self.config.preset.is_none()
                    && let Ok(Some(active)) = application.active_model_profile()
                {
                    application
                        .save_model_profile(&active, &self.config, &self.credentials)
                        .map_err(|error| error.to_string())
                } else {
                    application
                        .save_model_state(&self.config, &self.credentials)
                        .map_err(|error| error.to_string())
                }
            }
            // 未确权阶段没有项目应用：只改内存配置，确权后落盘。
            None => Ok(()),
        };
        match saved {
            Ok(()) => self.flash_message(
                UiMessage::new("tui.message_thinking_value")
                    .arg("value1", (next.label()).to_string()),
            ),
            Err(error) => {
                self.config = previous;
                self.flash_message(
                    UiMessage::new("tui.message_failed_to_save_thinking_level_value")
                        .arg("error", (error).to_string()),
                );
            }
        }
    }

    /// 订阅档位刷新（2026-11-28）：本地态从 Application 视图取 Host
    /// 同源档位词（attached 态由 native model_choices 到达时写入；
    /// DSH / 未确权保持空表，选择面不过滤）。
    fn refresh_plan_tiers(&mut self) {
        if let Some(application) = self.application.as_ref()
            && let Ok(view) = application.model_settings_view()
        {
            self.plan_tiers = vec![
                ("Kimi Coding Plan", view.kimi_tier.clone()),
                ("Hy Token Plan", view.hy_tier.clone()),
            ];
        }
    }

    /// 当前档位表快照（构造选择面时传入）。
    pub(super) fn plan_tiers(&self) -> Vec<(&'static str, String)> {
        self.plan_tiers.clone()
    }

    /// B9：控制面档案 → picker 摘要（含活动标记）。
    fn model_profile_summaries(&self) -> Vec<ProfileSummary> {
        let Some(application) = self.application.as_ref() else {
            return Vec::new();
        };
        let Ok(active) = application.active_model_profile() else {
            return Vec::new();
        };
        let Ok(profiles) = application.list_model_profiles() else {
            return Vec::new();
        };
        profiles
            .into_iter()
            .map(|profile| {
                let image_input = application
                    .load_model_profile(&profile.name)
                    .ok()
                    .flatten()
                    .is_some_and(|(config, _)| config.capabilities.accepts_image_input());
                ProfileSummary {
                    active: active.as_deref() == Some(profile.name.as_str()),
                    name: profile.name,
                    endpoint: profile.endpoint.clone(),
                    model: profile.model.clone(),
                    image_input,
                }
            })
            .collect()
    }

    /// B9：按名取档案 (config, credentials)。
    fn load_model_profile(
        &self,
        name: &str,
    ) -> Option<(crate::ModelConfig, crate::model::ProviderCredentials)> {
        self.application
            .as_ref()?
            .load_model_profile(name)
            .ok()
            .flatten()
    }

    /// B9：删除回退后同步内存镜像（config/credentials/descriptors）。
    fn sync_model_state_from_application(&mut self) {
        let Some(application) = self.application.as_ref() else {
            return;
        };
        if let Ok((config, credentials)) = application.model_state() {
            self.config = config;
            self.credentials = credentials;
            self.provider_descriptors = application.provider_descriptors(&self.credentials);
        }
    }

    /// 处理二级选择器的动作。确认预设时：同端点且已存有密钥 → 直接
    /// 保存切换；跨厂商或缺密钥 → 转入编辑器补密钥（清空旧厂商密钥，
    /// 避免把一家厂商的 key 发给另一家）。
    pub(super) fn apply_picker_action(&mut self, action: PickerAction) {
        if self.native.is_some() {
            self.apply_native_model_action(action);
        } else {
            self.apply_local_picker_action(action);
        }
    }

    fn apply_local_picker_action(&mut self, action: PickerAction) {
        match action {
            PickerAction::Continue | PickerAction::OpenPresetKey(_) => {}
            PickerAction::Cancel => {
                self.picker = None;
                self.picker_return = None;
                self.flash_message(UiMessage::new("tui.model_selection_cancelled"));
            }
            PickerAction::SelectDshModel {
                provider,
                model,
                effort,
            } => {
                self.picker = None;
                self.picker_return = None;
                self.submit_dsh_model(provider, model, effort);
            }
            PickerAction::OpenProfileEditor { edit } => {
                // INV-U1：进入编辑器前拍下导航态，取消时原位重建。
                self.picker_return = self.picker.as_ref().map(ModelPicker::snapshot);
                self.picker = None;
                match edit {
                    None => {
                        // B9（INV-M4/M5）：空白保守模板——绝不携带当前
                        // 配置冒充新档案（旧「身份谎言」入口已除）。
                        self.editor = Some(ModelEditor::new_profile_template(
                            self.provider_descriptors.clone(),
                        ));
                        self.flash_message(UiMessage::new(
                            "tui.no_custom_models_yet_create_the_first_one",
                        ));
                    }
                    Some(name) => match self.load_model_profile(&name) {
                        Some((config, credentials)) => {
                            self.editor = Some(ModelEditor::for_profile(
                                &name,
                                &config,
                                credentials,
                                self.provider_descriptors.clone(),
                            ));
                            self.flash_message(
                                UiMessage::new("tui.message_editing_profile_value")
                                    .arg("name", (name).to_string()),
                            );
                        }
                        None => self.flash_message(
                            UiMessage::new("tui.message_profile_value_not_found")
                                .arg("name", (name).to_string()),
                        ),
                    },
                }
            }
            PickerAction::SwitchProfile(name) => self.switch_local_profile(name),
            PickerAction::DeleteProfile(name) => self.delete_local_profile(name),
            PickerAction::SelectPreset(preset) => self.select_local_preset(preset),
        }
    }

    fn select_local_preset(&mut self, preset: &'static crate::presets::ModelPreset) {
        let mut config = self.config.clone();
        preset.apply(&mut config);
        if let Some(endpoint) = self.application.as_ref().and_then(|application| {
            application
                .glm_preset_endpoint(preset)
                .or_else(|| application.minimax_preset_endpoint(preset))
        }) {
            config.endpoint = endpoint.into();
        }
        config.thinking_level = None;
        let same_endpoint =
            self.config.endpoint.trim_end_matches('/') == config.endpoint.trim_end_matches('/');
        let has_key = |credentials: &crate::ProviderCredentials| {
            credentials
                .value(0)
                .is_some_and(|value| !value.trim().is_empty())
        };
        let (credentials, message) = if same_endpoint && has_key(&self.credentials) {
            (
                self.credentials.clone(),
                "tui.message_model_switched_to_value",
            )
        } else if let Some(restored) = self
            .application
            .as_ref()
            .and_then(|application| application.vendor_key(config.protocol, &config.endpoint))
            .filter(has_key)
        {
            (
                restored,
                "tui.message_model_switched_to_value_saved_key_restored",
            )
        } else {
            // Keep the picker position so cancelling key entry restores it.
            self.picker_return = self.picker.as_ref().map(ModelPicker::snapshot);
            self.picker = None;
            self.refresh_plan_tiers();
            let mut editor = ModelEditor::new_with_descriptors(
                &config,
                self.credentials.clone(),
                self.provider_descriptors.clone(),
                &self.plan_tiers(),
            );
            editor.apply_preset_and_focus_key(preset);
            self.editor = Some(editor);
            self.flash_message(
                UiMessage::new("tui.message_enter_the_api_key_for_value")
                    .arg("value1", preset.vendor.to_owned()),
            );
            return;
        };
        let result = self
            .application
            .as_ref()
            .ok_or_else(|| {
                self.locale
                    .text("tui.project_application_is_unavailable")
                    .to_owned()
            })
            .and_then(|application| {
                application
                    .save_model_state(&config, &credentials)
                    .map_err(|error| error.to_string())
            });
        match result {
            Ok(()) => {
                self.config = config;
                self.credentials = credentials;
                self.refresh_balance_now();
                self.picker = None;
                self.picker_return = None;
                self.flash_message(UiMessage::new(message).arg("value1", preset.name.to_owned()));
            }
            Err(error) => self.flash_message(
                UiMessage::new("tui.message_failed_to_save_model_value").arg("error", error),
            ),
        }
    }

    pub(super) fn apply_editor_action(&mut self, action: EditorAction) {
        if self.native.is_some() {
            self.apply_native_editor_action(action);
        } else {
            self.apply_local_editor_action(action);
        }
    }

    fn save_local_profile(&mut self, saved: ProfileSave) {
        let ProfileSave {
            name,
            original_name,
            config,
            credentials,
        } = saved;
        let Some(application) = self.application.as_ref() else {
            return;
        };
        // 改名 = 存新名 + 删旧名（INV-M3：旧档案数据不残留双份）。
        let renamed = original_name
            .as_deref()
            .is_some_and(|original| original != name);
        let saved = application.save_model_profile(&name, &config, &credentials);
        let result = match saved {
            Err(error) => Err(error.to_string()),
            Ok(()) => {
                if renamed && let Some(original) = &original_name {
                    let _ = application.delete_model_profile(original);
                }
                // 新建/编辑的档案即刻激活（原子换装）。
                application
                    .activate_model_profile(&name)
                    .map(|_| ())
                    .map_err(|error| error.to_string())
            }
        };
        match result {
            Ok(()) => {
                self.config = config;
                self.credentials = credentials;
                self.provider_descriptors = application.provider_descriptors(&self.credentials);
                self.refresh_balance_now();
                self.editor = None;
                self.picker_return = None;
                self.flash_message(
                    UiMessage::new("tui.message_profile_value_saved_and_activated")
                        .arg("name", (name).to_string()),
                );
            }
            Err(error) => {
                self.flash_message(
                    UiMessage::new("tui.message_failed_to_save_profile_value")
                        .arg("error", (error).to_string()),
                );
            }
        }
    }

    fn apply_local_editor_action(&mut self, action: EditorAction) {
        match action {
            EditorAction::Continue
            | EditorAction::SaveRemoteProfile(_)
            | EditorAction::SaveRemotePreset(_) => {}
            EditorAction::Cancel => {
                self.editor = None;
                // INV-U1（原位返回）：从 picker 进入的编辑器取消后，
                // 以快照原位重建 picker（层级 + 光标行），选择链路不
                // 因一次取消整体消失；档案数据未变，摘要重查即新。
                if let Some(snapshot) = self.picker_return.take() {
                    let profiles = self.model_profile_summaries();
                    self.refresh_plan_tiers();
                    let mut picker = ModelPicker::new(&self.config, profiles, &self.plan_tiers());
                    picker.restore_snapshot(snapshot);
                    self.picker = Some(picker);
                } else {
                    self.flash_message(UiMessage::new("tui.model_configuration_cancelled"));
                }
            }
            EditorAction::SaveProfile(saved) => self.save_local_profile(*saved),
            EditorAction::Save(saved) => {
                let (config, credentials) = *saved;
                match self
                    .application
                    .as_ref()
                    .ok_or_else(|| {
                        self.locale
                            .text("tui.project_application_is_unavailable")
                            .to_owned()
                    })
                    .and_then(|application| {
                        application
                            .save_model_state(&config, &credentials)
                            .map_err(|error| error.to_string())
                    }) {
                    Ok(()) => {
                        self.config = config;
                        self.credentials = credentials;
                        if let Some(application) = &self.application {
                            self.provider_descriptors =
                                application.provider_descriptors(&self.credentials);
                        }
                        // 端点或密钥可能已变化，触发立即重新查询。
                        self.refresh_balance_now();
                        self.flash_message(
                            UiMessage::new("tui.message_model_saved_value_value")
                                .arg("value1", (self.config.protocol).to_string())
                                .arg("value2", (self.config.model).to_string()),
                        );
                        self.editor = None;
                        self.picker_return = None;
                    }
                    Err(error) => {
                        self.flash_message(
                            UiMessage::new("tui.message_failed_to_save_model_value")
                                .arg("error", (error).to_string()),
                        );
                    }
                }
            }
        }
    }

    pub(super) fn start_prompt_suggestion(&mut self) -> bool {
        if let Some(reason) = self.suggestion_unavailable() {
            self.flash_message(reason);
            return true;
        }
        if self.suggestions.pending() || self.running || self.run_start_pending {
            self.flash_message(UiMessage::new("tui.suggestions_are_available_while_idle"));
            return true;
        }
        let Some(sender) = self.event_sender.clone() else {
            self.flash_message(UiMessage::new("tui.suggestion_channel_is_unavailable"));
            return true;
        };
        let prepared = self
            .application
            .as_mut()
            .ok_or_else(|| {
                self.locale
                    .text("tui.project_application_is_unavailable")
                    .to_owned()
            })
            .and_then(|application| {
                application
                    .prepare_prompt_suggestion()
                    .map_err(|error| error.to_string())
            });
        let prepared = match prepared {
            Ok(prepared) => prepared,
            Err(error) => {
                self.flash_status(error);
                return true;
            }
        };
        let (request, cancel) = self
            .suggestions
            .begin(self.input.generation())
            .expect("idle suggestion slot");
        let spawn = thread::Builder::new()
            .name("clat-prompt-suggestion".into())
            .spawn(move || {
                let outcome = prepared.generate(&cancel);
                let message =
                    UiEvent::Worker(WorkerMessage::PromptSuggestionFinished { request, outcome });
                let _ = sender.send(message);
            });
        if let Err(error) = spawn {
            self.finish_suggestion(
                request,
                true,
                Err(format!("failed to start suggestion worker: {error}")),
            );
            return true;
        }
        self.flash_message(UiMessage::new("tui.generating_a_manual_suggestion"));
        true
    }

    pub(super) fn submit_input(&mut self) {
        if self.dsh.is_some() && self.input.text().trim_start().starts_with('/') {
            let command = self.input.take().trim().to_owned();
            self.input.remember(command.clone());
            self.dispatch_dsh_command(&command);
            return;
        }
        if self.handle_language_command() {
            return;
        }
        let preview = self.input.text().trim().to_owned();
        if self.handle_local_presentation_command(&preview) {
            self.input.take();
            return;
        }
        if self.dsh.is_some() && !preview.starts_with('/') {
            if preview.starts_with("@ ") && self.handle_attachment_command(&preview) {
                self.input.take();
            } else {
                self.submit_dsh_composer(self.running);
            }
            return;
        }
        if self.dsh_connect.is_some() {
            self.flash_message(UiMessage::new("tui.dsh_connecting"));
            return;
        }
        if self.native.is_some() {
            let text = self.input.take().trim().to_owned();
            self.submit_native(text);
            return;
        }
        self.submit_local_input();
    }

    /// Standalone 模式下从命令面板直接执行 Slash 命令，保留输入框草稿、粘贴块与撤销栈。
    pub(super) fn execute_standalone_slash_command(&mut self, raw: &str) {
        let value = raw.trim();
        if value.is_empty() {
            return;
        }
        if self.handle_language_command_text(value) {
            return;
        }
        if self.handle_local_presentation_command(value) {
            return;
        }
        if self.handle_acp_command(value)
            || self.handle_share_command(value)
            || self.handle_attachment_command(value)
        {
            return;
        }
        if value == "/licenses" {
            self.open_license_notices();
            return;
        }
        self.submit_local_command(value);
    }

    fn submit_local_input(&mut self) {
        if self.clipboard_image_pending {
            self.flash_message(UiMessage::new(
                "tui.wait_for_clipboard_image_preparation_before_sending",
            ));
            return;
        }
        let value = self.input.take();
        let value = value.trim().to_owned();
        if self.handle_acp_command(&value) || self.handle_share_command(&value) {
            return;
        }
        if self.handle_attachment_command(&value) {
            return;
        }
        if value == "/licenses" {
            self.open_license_notices();
            return;
        }
        // 附件只随对话消息走：slash 命令不携带、也不清空（留待下一
        // 条消息）；纯附件（空文本）允许提交。
        let is_command = value.starts_with('/');
        if value.is_empty()
            && (self.attachments.is_empty() && self.share_drafts.items(&self.session_id).is_empty()
                || is_command)
        {
            return;
        }
        // 输入历史是进程内的（↑/↓ 召回）；跨重启的回忆来自会话的
        // transcript 投影（recent_inputs），命令输入永不落盘。
        self.input.remember(value.clone());

        // 命令语义全部在 core 注册表（INV-C1）：这里只剩「分发 → 渲染」。
        // 附件剥离/输入历史等输入路由留在前端。
        if is_command {
            self.submit_local_command(&value);
        } else {
            if !self.attachments.is_empty() && !self.config.capabilities.accepts_image_input() {
                self.input.insert_str(&value);
                self.flash_status(UiMessage::new("tui.this_model_cannot_send_images_switch_to_a_verified_vision_model_or_remove_the_draf"));
                return;
            }
            let paths = self.attachments.paths();
            if !self.start_run(value.clone(), paths) {
                // Admission/startup failures preserve the complete structured
                // draft and text so Enter is a lossless retry.
                self.input.insert_str(&value);
            }
        }
    }

    pub(super) fn open_license_notices(&mut self) {
        self.content_view = Some(ContentView::Notices);
        self.info_dialog = Some(InfoDialog::new(InfoDialogKind::Remote));
    }

    fn submit_local_command(&mut self, value: &str) {
        if value == "/suggest" {
            let _ = self.start_prompt_suggestion();
            return;
        }
        let outcome = match self.application.as_mut() {
            Some(application) => application.dispatch_command(value),
            None => Err(CommandError::Failed {
                message: self
                    .locale
                    .text("tui.project_application_is_unavailable")
                    .to_owned(),
            }),
        };
        match outcome {
            Ok(outcome) => self.render_command_outcome(outcome),
            Err(error) => self.flash_message(error.presentation()),
        }
    }

    /// 命令 outcome 的终端呈现：各 `Start*` 开对应弹窗（数据来自
    /// outcome，不再自查门面）、`SessionReset` 清视图状态、错误已在上
    /// 游 flash。纯渲染，无命令语义。
    pub(in crate::tui) fn reset_command_view(&mut self) {
        // /new 成功后的前端视图清空：用量指标归属会话（TUI-L04），
        // 新会话从零累计；路由桶同清（INV-C1 随会话归属）。
        self.clear_workbench_on_session_boundary();
        self.session_id = None;
        self.session_title = None;
        self.conversation = self.discovery.reset_conversation(&[]);
        self.conversation_scroll_from_bottom = 0;
        self.pinned_question = None;
        self.conversation_has_more = false;
        self.conversation_history_loading = false;
        self.conversation_history_windowed = false;
        self.input = InputBuffer::new(Vec::new());
        self.p1.early_abort.clear();
        self.session_usage = Usage::default();
        self.usage_routes.clear();
        self.last_turn_usage = None;
        self.run_usage_base = None;
        self.run_routes_base = None;
        self.run_route = None;
        self.run_usage_acc = Usage::default();
        self.clear_attachment_draft();
        let pending_paths = self
            .pending_native_steering
            .iter()
            .chain(self.recovered_native_steering.iter())
            .flat_map(|draft| draft.attachments.iter().cloned())
            .collect::<Vec<_>>();
        self.release_core_staged_attachment_paths(pending_paths);
        self.pending_native_steering.clear();
        self.native_steering_claim_credits.clear();
        self.recovered_native_steering.clear();
        self.flash_message(UiMessage::new("tui.new_conversation"));
    }

    fn show_command_content(&mut self, title: &'static str, text: String) {
        self.session_id = self
            .application
            .as_ref()
            .and_then(|app| app.current_session_id());
        self.content_view = Some(ContentView::Remote {
            title,
            text: text.into(),
        });
        self.info_dialog = Some(InfoDialog::new(InfoDialogKind::Remote));
    }

    fn open_command_model_picker(&mut self) {
        self.editor = None;
        self.picker_return = None;
        let profiles = self.model_profile_summaries();
        self.refresh_plan_tiers();
        self.picker = Some(ModelPicker::new(&self.config, profiles, &self.plan_tiers()));
        self.flash_message(UiMessage::new("tui.select_a_model"));
    }

    fn flash_presented(&mut self, message: clat_core::client_ports::presentation::PresentedText) {
        if let Some(presentation) = message.presentation {
            self.flash_message(*presentation);
        } else {
            self.flash_status(message.raw);
        }
    }

    fn open_history_query(
        &mut self,
        request: clat_core::client_ports::history::HistoryCommandRequest,
    ) {
        self.open_history_view(serde_json::json!({"kind":"loading"}));
        self.read_history_selection(request);
    }
    fn open_history_view(&mut self, value: serde_json::Value) {
        self.content_view = Some(ContentView::Host {
            title: "/history",
            value: Box::new(serde_json::json!({"kind":"history","history":value})),
        });
        self.info_dialog = Some(InfoDialog::new(InfoDialogKind::Remote));
    }
    fn show_vision_probe_started(&mut self) {
        // VP-1：探测异步执行，判定经 VisionProbeNotice 事件回流；
        // TUI 无需持有句柄（fire-and-forget + 状态栏通知）。
        self.flash_message(UiMessage::new(
            "tui.vision_probe_started_the_verdict_lands_here",
        ));
    }
    fn show_host_content(&mut self, title: &'static str, value: serde_json::Value) {
        self.content_view = Some(ContentView::Host {
            title,
            value: Box::new(value),
        });
        self.info_dialog = Some(InfoDialog::new(InfoDialogKind::Remote));
    }
    fn show_jobs(&mut self, value: serde_json::Value) {
        self.show_host_content("/jobs", serde_json::json!({"kind":"jobs","jobs":value}));
    }
    fn show_ui_consents(&mut self, presentation: Vec<UiMessage>) {
        self.show_host_content(
            "/ui-consents",
            serde_json::json!({"kind":"ui_consents","message":"","presentation":presentation}),
        );
    }

    fn show_schedules(&mut self, value: serde_json::Value) {
        self.show_host_content(
            "/schedule",
            serde_json::json!({"kind":"schedules","schedules":value}),
        );
    }
    fn render_command_outcome(&mut self, outcome: CommandOutcome) {
        match outcome {
            CommandOutcome::Status(message) => self.flash_presented(message),
            CommandOutcome::ShowHelp { commands } => {
                self.discovery.help_commands = commands;
                self.info_dialog = Some(InfoDialog::new(InfoDialogKind::Help));
            }
            CommandOutcome::ShowMcpStatus(view) => {
                self.mcp_view = Some(view);
                self.info_dialog = Some(InfoDialog::new(InfoDialogKind::Mcp));
            }
            CommandOutcome::ShowContext(view) => {
                self.context_view = Some(view);
                self.info_dialog = Some(InfoDialog::new(InfoDialogKind::Context));
            }
            CommandOutcome::ShowSkills(view) => {
                self.skills_view = Some(view);
                self.info_dialog = Some(InfoDialog::new(InfoDialogKind::Skills));
            }
            CommandOutcome::ShowMemory(view) => {
                self.content_view = Some(ContentView::Memory(view));
                self.info_dialog = Some(InfoDialog::new(InfoDialogKind::Memory));
            }
            CommandOutcome::ShowGoal(view) => {
                self.content_view = Some(ContentView::Goal(Box::new(view)));
                self.info_dialog = Some(InfoDialog::new(InfoDialogKind::Goal));
            }
            CommandOutcome::ShowSubagentStatus(view) => {
                self.content_view = Some(ContentView::SubagentStatus(view));
                self.info_dialog = Some(InfoDialog::new(InfoDialogKind::SubagentStatus));
            }
            CommandOutcome::StartPluginManagement => self.open_plugin_dialog(),
            CommandOutcome::StartModelSelection => self.open_command_model_picker(),
            CommandOutcome::StartSessionSelection { sessions } => {
                let current = self.session_id.clone();
                self.session_picker = Some(SessionPicker::new(sessions, current));
            }
            CommandOutcome::StartPermissionModeSelection { current } => {
                self.permission_picker = Some(
                    crate::tui::permission_picker::PermissionPicker::new(current),
                );
            }
            CommandOutcome::StartTitleEdit { prefill } => {
                self.rename_dialog = Some(RenameDialog::new(&prefill));
            }
            CommandOutcome::StartCompaction(handle) => {
                // 状态经 CompactionUpdated 事件回流（启动时 "compacting…"，
                // 完成/失败时结果文本）；Esc 取消。
                self.compact_handle = Some(handle);
            }
            CommandOutcome::StartVisionProbe(_) => self.show_vision_probe_started(),
            CommandOutcome::QueryHistory(request) => self.open_history_query(request),
            CommandOutcome::ShowJobs(jobs) => self.show_jobs(jobs),
            CommandOutcome::ShowSchedules(value) => self.show_schedules(value),
            CommandOutcome::ShowTask(text) => self.show_command_content("/task", text),
            CommandOutcome::ShowCapabilities(text) => {
                self.show_command_content("/capabilities", text)
            }
            CommandOutcome::ShowPrompts(parts) => self.show_host_content(
                "/prompt",
                serde_json::json!({"kind":"prompts","message":"","presentation":parts}),
            ),
            CommandOutcome::ShowUiConsents(view) => self.show_ui_consents(view.parts),
            CommandOutcome::StartTaskRun(task) => {
                self.start_controlled_run(Some(task));
            }
            CommandOutcome::StartGoalRun { message } => {
                if self.start_controlled_run(None) {
                    self.flash_status(message);
                }
            }
            CommandOutcome::StartPrompt { message } => {
                self.start_text_run(message);
            }
            CommandOutcome::SessionReset => self.reset_command_view(),
            CommandOutcome::QuitRequested => self.should_quit = true,
        }
    }

    /// 运行中提交 = 插话（DSH `steer()`）：消息入队，在下一次模型请求
    /// 边界并入；入队即刻在转录尾部出现 dim 的 pending 回显（INV-SV1），
    /// claim 时由 `SteeringApplied` 升级为正式用户块。run 已判定终态
    /// （NotRunning，W1-04 封口语义）时回退普通提交；回退提交若撞上
    /// 收尾窗口失败，文本退还编辑框——绝不丢用户输入。
    pub(super) fn steer_input(&mut self) {
        if self.dsh.is_some() {
            self.steer_dsh_composer();
            return;
        }
        if self.dsh_connect.is_some() {
            self.flash_message(UiMessage::new("tui.dsh_connecting"));
            return;
        }
        if self.run_start_pending {
            self.flash_message(UiMessage::new(
                "tui.attachment_admission_is_already_in_progress",
            ));
            return;
        }
        if self.clipboard_image_pending {
            self.flash_message(UiMessage::new(
                "tui.wait_for_clipboard_image_preparation_before_sending",
            ));
            return;
        }
        let value = self.input.take();
        let value = value.trim().to_owned();
        if self.handle_share_command(&value) {
            return;
        }
        if self.handle_attachment_command(&value) {
            return;
        }
        if value.is_empty()
            && self.attachments.is_empty()
            && self.share_drafts.items(&self.session_id).is_empty()
        {
            return;
        }
        if value.starts_with('/') {
            // slash 命令只作用于空闲态；退还输入，避免用户丢字。
            self.input.insert_str(&value);
            self.flash_message(UiMessage::new(
                "tui.slash_commands_run_when_idle_steering_sends_plain_text",
            ));
            return;
        }
        if !self.attachments.is_empty() && !self.config.capabilities.accepts_image_input() {
            self.input.insert_str(&value);
            self.flash_status(UiMessage::new("tui.this_model_cannot_send_images_switch_to_a_verified_vision_model_or_remove_the_draf"));
            return;
        }
        self.input.remember(value.clone());
        let paths = self.attachments.paths();
        if !paths.is_empty() || !self.share_drafts.items(&self.session_id).is_empty() {
            // `steer` admits staged images before pushing the pending message.
            // That can decode/normalize up to eight inputs, so use the same
            // sole-owner handoff as initial attachment admission instead of
            // blocking crossterm's render/input loop.
            if !self.start_image_steering_admission(value.clone(), paths) {
                self.input.insert_str(&value);
            }
            return;
        }
        let outcome = self.application.as_ref().map(|application| {
            application.steer(crate::message::PendingMessage::from_front_end(
                value.clone(),
                None,
                paths.clone(),
            ))
        });
        match outcome {
            Some(SteerOutcome::Queued { .. }) => {
                self.commit_local_steering_echo(value, paths);
            }
            Some(SteerOutcome::Refused { reason, .. }) => {
                self.input.insert_str(&value);
                self.flash_message(
                    UiMessage::new("tui.message_steering_refused_value")
                        .arg("reason", (reason).to_string()),
                );
            }
            // Run already sealed: fall back to an ordinary submission with
            // the exact same image draft. Success transfers ownership;
            // startup failure preserves both text and ordered attachments.
            _ => {
                let fallback = value.clone();
                if !self.start_run(value, paths) {
                    self.input.insert_str(&fallback);
                }
            }
        }
    }

    /// Run image-steering admission off the terminal thread. The active run
    /// intentionally remains live: only the `TrustedProjectApplication`
    /// facade moves briefly, and ordinary run events continue through the
    /// frontend-local channel. No draft is cleared until the worker returns a
    /// durable `Queued` outcome.
    fn start_image_steering_admission(
        &mut self,
        prompt: String,
        attachments: Vec<std::path::PathBuf>,
    ) -> bool {
        let sender = self
            .event_sender
            .clone()
            .expect("event channel is installed by run()");
        let Some(application) = self.application.take() else {
            self.flash_message(UiMessage::new("tui.project_application_is_unavailable"));
            return false;
        };
        let share_owner = self.session_id.clone();
        let (share_ids, share_selections) = self.session_share_submission();
        let client_id = (!share_ids.is_empty()).then(|| uuid::Uuid::new_v4().to_string());
        let (handoff, received) = mpsc::sync_channel::<TrustedProjectApplication>(0);
        let worker_sender = sender.clone();
        let spawn = thread::Builder::new()
            .name("clat-steering-admission".into())
            .spawn(move || {
                let Ok(application) = received.recv() else {
                    return;
                };
                let message = crate::message::PendingMessage::from_front_end(
                    prompt.clone(),
                    client_id.clone(),
                    attachments,
                );
                let outcome = match application.freeze_session_share_message(
                    message,
                    &share_selections,
                    &crate::CancelToken::new(),
                ) {
                    Ok(message) => application.steer(message),
                    Err(error) => SteerOutcome::Refused {
                        reason: error.to_string(),
                        receipt: None,
                    },
                };
                let message = UiEvent::Worker(WorkerMessage::SteeringAdmissionFinished(Box::new(
                    SteeringAdmissionFinished {
                        application,
                        prompt,
                        outcome,
                        share_owner,
                        share_ids,
                        client_id,
                    },
                )));
                if let Err(error) = worker_sender.send(message)
                    && let UiEvent::Worker(WorkerMessage::SteeringAdmissionFinished(finished)) =
                        error.0
                {
                    // The terminal disappeared while it was the only holder
                    // of the facade. Close explicitly so an active run cannot
                    // outlive the UI process through a detached owner.
                    let _ = finished.application.close();
                }
            });
        if let Err(error) = spawn {
            self.application = Some(application);
            self.flash_status(format!(
                "failed to start steering admission worker: {error}"
            ));
            return false;
        }
        if let Err(error) = handoff.send(application) {
            self.application = Some(error.0);
            self.flash_status("steering admission worker terminated before handoff");
            return false;
        }
        self.run_start_pending = true;
        self.steering_admission_pending = true;
        self.flash_message(UiMessage::new("tui.preparing_steering_images"));
        true
    }

    /// "已配置"判定按数据源分家。经典模式本地 `config` 全量在握
    /// （model + endpoint）；attach 壳的宿主投影从不携带 endpoint
    /// （路由脱敏纪律），配置权威在宿主——快照报了模型名即为可用，
    /// 不能拿本地缺 endpoint 否决宿主事实（2026-09-15 实机缺陷：默认
    /// 拓扑下标题恒 "not configured"、prompt 提交恒被拒、/model 选完
    /// 也不变）。
    pub(in crate::tui) fn model_ready(&self) -> bool {
        if self.native.is_some() {
            !self.config.model.trim().is_empty()
        } else {
            self.config.is_configured()
        }
    }

    /// 把一次普通 run 的完整 pre-commit admission 交给有界 worker。
    ///
    /// 返回 true 只表示 handoff 已建立；附件在 RunStartFinished 成功时
    /// 才清空，异步失败则由该消息处理器恢复原文本。线程创建/移交失败
    /// 会同步返回 false，调用方据此立即恢复文本。
    pub(super) fn start_run(
        &mut self,
        prompt: String,
        attachments: Vec<std::path::PathBuf>,
    ) -> bool {
        if !self.require_configured_model() {
            return false;
        }
        let (share_ids, share_selections) = self.session_share_submission();
        if attachments.is_empty() && share_ids.is_empty() {
            return self.start_text_run(prompt);
        }
        let includes_images = !attachments.is_empty();
        if includes_images && !self.image_admission_available() {
            return false;
        }
        let sender = self
            .event_sender
            .clone()
            .expect("event channel is installed by run()");
        let Some(application) = self.application.take() else {
            self.flash_message(UiMessage::new("tui.project_application_is_unavailable"));
            return false;
        };
        let share_owner = self.session_id.clone();
        // Spawn before moving the application. If the OS refuses the thread,
        // the frontend still owns the exact live application and can retry.
        let (handoff, received) = mpsc::sync_channel::<TrustedProjectApplication>(0);
        let worker_sender = sender.clone();
        let spawn = thread::Builder::new()
            .name("clat-run-admission".into())
            .spawn(move || {
                let Ok(mut application) = received.recv() else {
                    return;
                };
                let (completion, completed) = mpsc::channel();
                let gate = RunStartGate::closed();
                let message = crate::message::PendingMessage::from_front_end(
                    prompt.clone(),
                    (!share_ids.is_empty()).then(|| uuid::Uuid::new_v4().to_string()),
                    attachments,
                );
                let message = application.freeze_session_share_message(
                    message,
                    &share_selections,
                    &crate::CancelToken::new(),
                );
                let request = message.map(|message| ApplicationRunRequest {
                    message,
                    asker: Some(Arc::new(ChannelUserAsker::new(worker_sender.clone()))),
                    approver: Arc::new(ChannelApprover::new(worker_sender.clone())),
                    events: Box::new(DeferredChannelEventSink::new(
                        worker_sender.clone(),
                        gate.clone(),
                    )),
                    completion,
                });
                let outcome = request
                    .and_then(|request| application.start_run(request))
                    .map(|handle| PreparedTuiRun {
                        handle,
                        completed,
                        gate,
                    });
                let message = UiEvent::Worker(WorkerMessage::RunStartFinished(Box::new(
                    RunStartFinished {
                        application,
                        prompt,
                        outcome,
                        share_owner,
                        share_ids,
                    },
                )));
                if let Err(error) = worker_sender.send(message) {
                    // The terminal went away during admission. Never leave a
                    // core run blocked on the first-event gate, and close the
                    // recovered application explicitly after cancellation.
                    if let UiEvent::Worker(WorkerMessage::RunStartFinished(finished)) = error.0 {
                        let RunStartFinished {
                            application,
                            outcome,
                            ..
                        } = *finished;
                        if let Ok(started) = outcome {
                            started.handle.cancel();
                            started.gate.open();
                            let _ = started.handle.join();
                        }
                        let _ = application.close();
                    }
                }
            });
        if let Err(error) = spawn {
            self.application = Some(application);
            self.flash_status(format!("failed to start admission worker: {error}"));
            return false;
        }
        if let Err(error) = handoff.send(application) {
            self.application = Some(error.0);
            self.flash_status("admission worker terminated before handoff");
            return false;
        }
        self.run_start_pending = true;
        self.steering_admission_pending = false;
        self.flash_message(UiMessage::new(if includes_images {
            "tui.preparing_attachments"
        } else {
            "input.share_freezing"
        }));
        true
    }

    /// Text-only startup has no image decode/normalization work and retains
    /// the established synchronous handoff. This keeps the application
    /// continuously available for the overwhelmingly common fast path.
    fn start_text_run(&mut self, prompt: String) -> bool {
        self.start_text_run_kind(prompt, false)
    }

    pub(super) fn start_text_run_kind(&mut self, prompt: String, queued: bool) -> bool {
        let (message, sent_shares) = match self.freeze_local_session_shares(
            crate::message::PendingMessage::text(prompt.clone()),
            queued,
        ) {
            Ok(prepared) => prepared,
            Err(error) => {
                self.flash_status(error);
                return false;
            }
        };
        let message = message.with_summary_locale(self.locale.locale);
        let share_owner = self.session_id.clone();
        let sender = self
            .event_sender
            .clone()
            .expect("event channel is installed by run()");
        let (completion, completed) = mpsc::channel();
        let request = ApplicationRunRequest {
            message,
            asker: Some(Arc::new(ChannelUserAsker::new(sender.clone()))),
            approver: Arc::new(ChannelApprover::new(sender.clone())),
            events: Box::new(ChannelEventSink(sender.clone())),
            completion,
        };
        let handle = match self
            .application
            .as_mut()
            .ok_or_else(|| {
                self.locale
                    .text("tui.project_application_is_unavailable")
                    .to_owned()
            })
            .and_then(|application| {
                let result = if queued {
                    application.start_pending_input(request)
                } else {
                    application.start_run(request).map(Some)
                };
                result.map_err(|error| error.to_string())
            }) {
            Ok(Some(handle)) => handle,
            Ok(None) => return false,
            Err(error) => {
                self.flash_message(
                    UiMessage::new("tui.message_failed_to_start_run_value")
                        .arg("error", (error).to_string()),
                );
                return false;
            }
        };
        self.share_drafts.committed(&share_owner, &sent_shares);
        self.run_epoch += 1;
        let epoch = self.run_epoch;
        if queued {
            self.p1.early_abort.clear();
        } else {
            self.p1.early_abort.arm(prompt.clone());
        }
        self.conversation.push_user(prompt);
        self.pin_latest_question();
        self.run_handle = Some(handle);
        self.running = true;
        // CONT-1（C1）：新 run 开工即清上一 run 的常驻终态。
        self.terminal_status = None;
        self.terminal_presentation = None;
        self.run_usage_base = Some(self.session_usage.clone());
        self.run_usage_acc = Usage::default();
        self.run_routes_base = Some(self.usage_routes.clone());
        self.run_route = None;
        self.flash_message(UiMessage::new("tui.starting_model"));
        self.restore_next_recovered_steering();
        thread::spawn(move || {
            if let Ok(result) = completed.recv() {
                let _ = sender.send(UiEvent::Worker(WorkerMessage::Done { epoch, result }));
            }
        });
        true
    }

    fn start_controlled_run(&mut self, task: Option<crate::task::TaskResume>) -> bool {
        if !self.model_ready() {
            self.flash_message(UiMessage::new(
                "tui.model_is_not_configured_run_model_first",
            ));
            return false;
        }
        let sender = self
            .event_sender
            .clone()
            .expect("event channel is installed by run()");
        let (completion, completed) = mpsc::channel();
        let request = ApplicationRunRequest {
            message: crate::message::PendingMessage::text(String::new())
                .with_summary_locale(self.locale.locale),
            asker: Some(Arc::new(ChannelUserAsker::new(sender.clone()))),
            approver: Arc::new(ChannelApprover::new(sender.clone())),
            events: Box::new(ChannelEventSink(sender.clone())),
            completion,
        };
        let (handle, prompt) = match self
            .application
            .as_mut()
            .ok_or_else(|| {
                self.locale
                    .text("tui.project_application_is_unavailable")
                    .to_owned()
            })
            .and_then(|application| {
                match task {
                    Some(task) => application.start_task_run(task, request),
                    None => application.start_goal_run(request),
                }
                .map_err(|error| error.to_string())
            }) {
            Ok(started) => started,
            Err(error) => {
                self.flash_message(
                    UiMessage::new("tui.message_failed_to_start_goal_value")
                        .arg("error", (error).to_string()),
                );
                return false;
            }
        };
        self.run_epoch += 1;
        let epoch = self.run_epoch;
        if !prompt.is_empty() {
            self.conversation.push_user(prompt);
            self.pin_latest_question();
        }
        self.conversation_scroll_from_bottom = 0;
        self.run_handle = Some(handle);
        self.running = true;
        // CONT-1（C1）：新 run 开工即清上一 run 的常驻终态。
        self.terminal_status = None;
        self.terminal_presentation = None;
        self.run_usage_base = Some(self.session_usage.clone());
        self.run_usage_acc = Usage::default();
        self.run_routes_base = Some(self.usage_routes.clone());
        self.run_route = None;
        self.flash_message(UiMessage::new("tui.starting_explicit_continuation"));
        thread::spawn(move || {
            if let Ok(result) = completed.recv() {
                let _ = sender.send(UiEvent::Worker(WorkerMessage::Done { epoch, result }));
            }
        });
        true
    }
}

impl App {
    fn switch_local_profile(&mut self, name: String) {
        let Some(application) = self.application.as_ref() else {
            return;
        };
        match application.activate_model_profile(&name) {
            Ok(Some((config, credentials))) => {
                self.config = config;
                self.credentials = credentials;
                self.provider_descriptors = application.provider_descriptors(&self.credentials);
                self.refresh_balance_now();
                self.picker = None;
                self.picker_return = None;
                self.flash_message(
                    UiMessage::new("tui.message_switched_to_profile_value")
                        .arg("name", (name).to_string()),
                );
            }
            Ok(None) => self.flash_message(
                UiMessage::new("tui.message_profile_value_not_found")
                    .arg("name", (name).to_string()),
            ),
            Err(error) => self.flash_message(
                UiMessage::new("tui.message_switch_failed_value").arg("error", (error).to_string()),
            ),
        }
    }
    fn delete_local_profile(&mut self, name: String) {
        let Some(application) = self.application.as_ref() else {
            return;
        };
        match application.delete_model_profile_with_fallback(&name) {
            Ok(()) => {
                // 活动态可能已回退（首档案/出厂默认）——同步镜像。
                self.sync_model_state_from_application();
                self.picker = None;
                self.picker_return = None;
                self.flash_message(
                    UiMessage::new("tui.message_profile_value_deleted")
                        .arg("name", (name).to_string()),
                );
            }
            Err(error) => self.flash_message(
                UiMessage::new("tui.message_delete_failed_value").arg("error", (error).to_string()),
            ),
        }
    }
    fn commit_local_steering_echo(&mut self, value: String, paths: Vec<PathBuf>) {
        let draft_count = paths.len();
        let pending = if value.is_empty() {
            format!("[{draft_count} image(s)]")
        } else if draft_count == 0 {
            value.clone()
        } else {
            format!("{value}\n[{draft_count} image(s)]")
        };
        self.conversation.push_pending_steering(pending);
        self.remember_native_steering(value, paths);
        self.attachments.clear();
        self.flash_message(UiMessage::new(
            "tui.steering_queued_applies_at_the_next_model_step",
        ));
    }
    fn require_configured_model(&mut self) -> bool {
        if !self.model_ready() {
            self.flash_message(UiMessage::new(
                "tui.model_is_not_configured_run_model_first",
            ));
            return false;
        }
        true
    }
}

impl App {
    fn image_admission_available(&mut self) -> bool {
        if self.run_start_pending {
            self.flash_message(UiMessage::new(
                "tui.run_startup_is_already_preparing_attachments",
            ));
            return false;
        }
        true
    }
}
