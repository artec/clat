use super::*;
mod ask;
pub(super) mod chrome;

/// 边框左右各 1 列，再加上 [`COMPOSER_PAD`]，然后去掉行首 `❯ `。
fn composer_text_columns(width: u16) -> usize {
    width
        .saturating_sub(2 + COMPOSER_PAD * 2 + INPUT_MARKER_WIDTH as u16)
        .max(1) as usize
}

/// 计算输入框视口顶部滚动行，确保光标行始终可见且不越界。
pub(super) fn composer_viewport_scroll(
    total_rows: usize,
    body_rows: usize,
    cursor_row: usize,
    current_scroll: usize,
) -> usize {
    let body = body_rows.max(1);
    let max_scroll = total_rows.saturating_sub(body);
    let mut scroll = current_scroll.min(max_scroll);
    if cursor_row < scroll {
        scroll = cursor_row;
    } else if cursor_row >= scroll + body {
        scroll = cursor_row + 1 - body;
    }
    scroll.min(max_scroll)
}

/// 渲染 `ask_user` 自定义输入行：光标位于末尾时保留 `❯ text_` 样式（兼容既有快照），
/// 光标在中间时以反显高亮光标字符，长文本按可用宽度折行展示。
fn ask_custom_input_lines(buffer: &InputBuffer, inner_width: usize) -> Vec<Line<'static>> {
    let text = buffer.text();
    let cursor = buffer.cursor().min(text.len());
    let text_width = inner_width.saturating_sub(INPUT_MARKER_WIDTH).max(1);
    if cursor == text.len() && UnicodeWidthStr::width(text) < text_width && !text.contains('\n') {
        return vec![Line::from(vec![
            Span::styled(
                glyphs::prompt_arrow(),
                theme::style(theme::Role::UserMarker),
            ),
            Span::raw(text.to_owned()),
            Span::styled("_", theme::style(theme::Role::Faint)),
        ])];
    }
    let rows = buffer.visual_rows(text_width);
    let (cursor_row, cursor_col) = buffer.cursor_position(text_width);
    rows.into_iter()
        .enumerate()
        .map(|(index, row)| {
            let prefix = if index == 0 {
                Span::styled(
                    glyphs::prompt_arrow(),
                    theme::style(theme::Role::UserMarker),
                )
            } else {
                Span::raw("  ")
            };
            if index != cursor_row {
                return Line::from(vec![prefix, Span::raw(row)]);
            }
            let mut spans = vec![prefix];
            let (before, cur, after) = split_at_display_col(&row, cursor_col);
            if !before.is_empty() {
                spans.push(Span::raw(before));
            }
            if let Some(ch) = cur {
                spans.push(Span::styled(ch, theme::style(theme::Role::Selected)));
            } else {
                spans.push(Span::styled("_", theme::style(theme::Role::Faint)));
            }
            if !after.is_empty() {
                spans.push(Span::raw(after));
            }
            Line::from(spans)
        })
        .collect()
}

fn split_at_display_col(row: &str, target_col: usize) -> (String, Option<String>, String) {
    let mut col = 0usize;
    for (idx, ch) in row.char_indices() {
        if col >= target_col {
            let end = idx + ch.len_utf8();
            return (
                row[..idx].to_owned(),
                Some(row[idx..end].to_owned()),
                row[end..].to_owned(),
            );
        }
        col += UnicodeWidthChar::width(ch).unwrap_or(0);
    }
    (row.to_owned(), None, String::new())
}

impl App {
    /// Resolve presentation inputs before measuring or wrapping text.
    pub(super) fn render_version(&self) -> &'static str {
        #[cfg(test)]
        if let Some(version) = self.fixture.version {
            return version;
        }
        env!("CARGO_PKG_VERSION")
    }

    pub(super) fn scroll_up(&mut self, amount: usize) {
        self.conversation_scroll_from_bottom =
            self.conversation_scroll_from_bottom.saturating_add(amount);
        self.maybe_load_older_conversation();
    }

    pub(super) fn scroll_down(&mut self, amount: usize) {
        self.conversation_scroll_from_bottom =
            self.conversation_scroll_from_bottom.saturating_sub(amount);
    }

    pub(super) fn conversation_indicator_rows(&self) -> usize {
        usize::from(self.conversation_history_windowed || self.conversation_history_loading)
    }

    pub(super) fn conversation_visible_rows(&self) -> usize {
        (self.conversation_area.height as usize).saturating_sub(self.conversation_indicator_rows())
    }

    /// Trigger a single older-page load once the reading position is within
    /// roughly one viewport of the loaded window's top.
    pub(super) fn maybe_load_older_conversation(&mut self) {
        if !self.conversation_has_more || self.conversation_history_loading {
            return;
        }
        let visible = self.conversation_visible_rows().max(1);
        let total = self.conversation_rows;
        let max_start = total.saturating_sub(visible);
        let start = max_start.saturating_sub(self.conversation_scroll_from_bottom.min(max_start));
        if start > visible {
            return;
        }

        if self.dsh.is_some() {
            self.dsh_load_older_history();
            return;
        }
        if self.native.is_some() {
            self.native_load_older_history();
            return;
        }
        let Some(before_seq) = self.conversation.first_replay_seq() else {
            self.conversation_has_more = false;
            return;
        };
        self.conversation_history_loading = true;
        let page = self
            .application
            .as_ref()
            .ok_or_else(|| {
                self.locale
                    .text("tui.project_application_is_unavailable")
                    .to_owned()
            })
            .and_then(|application| {
                application
                    .session_history(Some(before_seq), CONVERSATION_HISTORY_PAGE_MESSAGES)
                    .map_err(|error| error.to_string())
            });
        match page {
            Ok(page) => self.prepend_conversation_page(&page.events, page.has_more),
            Err(error) => {
                self.conversation_history_loading = false;
                self.flash_message(
                    UiMessage::new("tui.message_history_load_failed_value")
                        .arg("error", (error).to_string()),
                );
            }
        }
    }

    /// Preserve item identities across a prefix insert and changes in folding.
    pub(super) fn prepend_conversation_page(
        &mut self,
        events: &[crate::session::replay::ReplayEvent],
        has_more: bool,
    ) {
        let width = conversation_wrap_width(self.conversation_area);
        self.conversation
            .set_rounds_context(self.conversation_has_more);
        self.conversation.ensure_rendered(width);
        let before = self.conversation.total_lines(self.card_visibility);
        let viewport_anchor = self
            .conversation
            .row_anchor(self.conversation_start, self.card_visibility);
        let selection_anchors = self
            .selection
            .as_ref()
            .filter(|selection| selection.kind == SelectionKind::Conversation)
            .map(|selection| {
                (
                    self.conversation
                        .row_anchor(selection.anchor.row, self.card_visibility),
                    self.conversation
                        .row_anchor(selection.head.row, self.card_visibility),
                )
            });
        self.conversation.prepend_replay(events);
        self.conversation.set_rounds_context(has_more);
        self.conversation.ensure_rendered(width);
        for anchor in [
            viewport_anchor,
            selection_anchors.and_then(|v| v.0),
            selection_anchors.and_then(|v| v.1),
        ]
        .into_iter()
        .flatten()
        {
            self.conversation.preserve_round_for_identity(anchor.0);
        }
        self.conversation.ensure_rendered(width);
        let after = self.conversation.total_lines(self.card_visibility);
        let inserted = after.saturating_sub(before);
        let start = viewport_anchor
            .and_then(|anchor| {
                self.conversation
                    .row_for_anchor(anchor, self.card_visibility)
            })
            .unwrap_or_else(|| self.conversation_start.saturating_add(inserted));
        self.conversation_start = start;
        self.conversation_scroll_from_bottom = after
            .saturating_sub(self.conversation_visible_rows())
            .saturating_sub(start);
        self.conversation_rows = after;
        let mapped_selection = selection_anchors.map(|(anchor, head)| {
            (
                anchor.and_then(|a| self.conversation.row_for_anchor(a, self.card_visibility)),
                head.and_then(|a| self.conversation.row_for_anchor(a, self.card_visibility)),
            )
        });
        if let Some(selection) = self
            .selection
            .as_mut()
            .filter(|selection| selection.kind == SelectionKind::Conversation)
        {
            selection.anchor.row = mapped_selection
                .and_then(|v| v.0)
                .unwrap_or_else(|| selection.anchor.row.saturating_add(inserted));
            selection.head.row = mapped_selection
                .and_then(|v| v.1)
                .unwrap_or_else(|| selection.head.row.saturating_add(inserted));
        }
        self.conversation_has_more = has_more;
        self.conversation_history_loading = false;
        self.conversation_history_windowed = true;
    }

    pub(super) fn toggle_compaction_at_viewport(&mut self) -> bool {
        let width = conversation_wrap_width(self.conversation_area);
        self.conversation.ensure_rendered(width);
        let Some(anchor) = self.conversation.toggle_compaction_at(
            self.conversation_start,
            self.conversation_start + self.conversation_visible_rows(),
            self.card_visibility,
        ) else {
            return false;
        };
        self.conversation.ensure_rendered(width);
        let total = self.conversation.total_lines(self.card_visibility);
        let start = self.conversation_start.min(anchor);
        self.conversation_scroll_from_bottom = total
            .saturating_sub(self.conversation_visible_rows())
            .saturating_sub(start);
        self.conversation_rows = total;
        true
    }

    pub(super) fn toggle_round_at_viewport(&mut self) -> bool {
        let width = conversation_wrap_width(self.conversation_area);
        self.conversation
            .set_rounds_context(self.conversation_has_more);
        self.conversation.ensure_rendered(width);
        let Some(anchor) = self.conversation.toggle_replay_round_at(
            self.conversation_start,
            self.conversation_start + self.conversation_visible_rows(),
            self.card_visibility,
        ) else {
            return false;
        };
        let relative = anchor.saturating_sub(self.conversation_start);
        self.conversation.ensure_rendered(width);
        let total = self.conversation.total_lines(self.card_visibility);
        let start = anchor.saturating_sub(relative);
        self.conversation_scroll_from_bottom = total
            .saturating_sub(self.conversation_visible_rows())
            .saturating_sub(start);
        self.conversation_rows = total;
        true
    }

    /// 原地展开/折叠指定内容行处的只读探索分组或单张工具卡，并锚定视口行防止跳动（TUI-OC-06）。
    pub(super) fn toggle_tool_or_group_at_row(&mut self, content_row: usize) -> bool {
        let width = conversation_wrap_width(self.conversation_area);
        self.conversation.ensure_rendered(width);
        let Some(anchor_row) = self
            .conversation
            .toggle_tool_or_group_at_row(content_row, self.card_visibility)
        else {
            return false;
        };
        self.reanchor_conversation_after_toggle(anchor_row);
        true
    }

    /// `Alt+O`：切换视口内首个可见探索分组或工具卡并锚定视口行（TUI-OC-06）。
    pub(super) fn toggle_tool_or_group_at_viewport(&mut self) -> bool {
        let width = conversation_wrap_width(self.conversation_area);
        self.conversation.ensure_rendered(width);
        let Some(anchor_row) = self.conversation.toggle_tool_or_group_in_viewport(
            self.conversation_start,
            self.conversation_start + self.conversation_visible_rows(),
            self.card_visibility,
        ) else {
            return false;
        };
        self.reanchor_conversation_after_toggle(anchor_row);
        true
    }

    fn reanchor_conversation_after_toggle(&mut self, anchor_row: usize) {
        let relative = anchor_row.saturating_sub(self.conversation_start);
        let total = self.conversation.total_lines(self.card_visibility);
        let visible = self.conversation_visible_rows();
        let start = anchor_row.saturating_sub(relative);
        self.conversation_scroll_from_bottom = total.saturating_sub(visible).saturating_sub(start);
        self.conversation_rows = total;
    }

    /// 输入框文本的可用宽度：内容区宽减去行首前缀（`❯ ` / 两个空格）。
    /// 换行、光标定位与鼠标选区映射统一使用该宽度。
    pub(super) fn input_text_width(&self) -> usize {
        composer_text_columns(self.input_area.width)
    }

    fn screen_layout(&self, area: Rect) -> super::layout_v2::ScreenLayout {
        let compact = super::layout_v2::effective_compact(self.appearance.compact, area.height);
        let hpad = if compact { 1 } else { 2 };
        let inset = area.inner(Margin::new(hpad, 0));
        let composer_rows = if self.inline_dock_active() {
            self.inline_dock_rows(area)
        } else {
            self.composer_rows(inset)
        };
        let layout = super::layout_v2::ScreenLayout::compute(super::layout_v2::ScreenParams {
            area,
            user_compact: self.appearance.compact,
            composer_rows: composer_rows as u16,
            turn: self.running,
            suggestions: self.suggestion_rows() as u16,
        });
        debug_assert!(layout.admitted_suggestions <= layout.composer.height.saturating_add(1));
        layout
    }

    pub(super) fn draw(&mut self, frame: &mut Frame) {
        let area = frame.area();
        super::osc8::begin_frame();
        super::draw_pipeline::reset_cursor();
        super::layout_v2::note_frame_rows(area.height);
        let frame_compact =
            super::layout_v2::effective_compact(self.appearance.compact, area.height);
        popup::COMPACT.set(frame_compact);
        let _restore_compact = RestoreCompact(self.appearance.compact);
        self.prepare_frame(frame);
        if self.language_picker.is_some() {
            self.draw_language(frame, area);
            self.layout.draw_close(frame);
            return;
        }
        // 未确权：不渲染主界面，清屏后只画确权对话框。
        if self.trust_prompt {
            frame.render_widget(Clear, area);
            render_trust_dialog(frame, area, self.project.root(), self.locale);
            return;
        }
        self.paint_main(frame, area);
    }

    fn paint_main(&mut self, frame: &mut Frame, area: Rect) {
        self.conversation.set_locale(self.locale);
        self.request_header_branch();
        let tick = self.animation_tick();
        let streaming = self.running.then(|| marker_frame(tick));
        self.conversation.set_stream_marker(streaming);
        self.expire_status();
        let screen = self.screen_layout(area);
        let dock_active = self.inline_dock_active();
        self.conversation_area = screen.scrollback;
        self.prepare_transcript_layout();
        self.assign_dock_or_input(screen, dock_active);
        self.sync_find_anchor();
        self.draw_header(frame, screen.top);
        self.draw_conversation(frame, self.conversation_area);
        self.draw_turn_status(frame, screen.turn, tick);
        if !dock_active {
            self.sync_input_scroll(self.input_area);
            self.draw_input(frame, self.input_area);
            self.draw_command_picker(frame);
            self.draw_file_picker(frame);
        }
        self.draw_conversation_find(frame);
        self.draw_status_bar(frame, screen.shortcuts, tick);
        self.draw_modal_layer(frame, area);
        if !self.discovery_modal_open() && self.workbench.is_none() {
            self.paint_block_viewer(frame, area);
        }
        self.layout.draw_close(frame);
    }

    fn assign_dock_or_input(&mut self, screen: super::layout_v2::ScreenLayout, dock_active: bool) {
        if dock_active {
            self.p1.dock_area = screen.composer;
            self.input_area = Rect::default();
        } else {
            self.p1.dock_area = Rect::default();
            self.input_area = screen.composer;
        }
    }

    fn prepare_frame(&mut self, frame: &mut Frame) {
        let area = frame.area();
        let palette = theme::current();
        if !palette.is_bandless() {
            frame.render_widget(
                Block::default().style(
                    Style::default()
                        .fg(palette.text_primary)
                        .bg(palette.bg_base),
                ),
                area,
            );
        }
        self.layout.close.set(Rect::default());
        self.layout.tabs.clear();
        self.layout.hover_rows.borrow_mut().clear();
        if let Some(picker) = self.session_picker.as_mut() {
            picker.locale = self.locale;
        }
        if let Some(picker) = self.picker.as_mut() {
            picker.locale = self.locale;
        }
        if let Some(picker) = self.permission_picker.as_mut() {
            picker.locale = self.locale;
        }
        if let Some(editor) = self.editor.as_mut() {
            editor.locale = self.locale;
        }
    }
    pub(super) fn inline_permission_dock(&self) -> bool {
        self.pending_permission
            .as_ref()
            .is_some_and(|pending| !pending.fullscreen)
    }

    pub(super) fn inline_ask_dock(&self) -> bool {
        self.pending_ask_user
            .as_ref()
            .is_some_and(|pending| pending.plan_review.is_none() && !pending.fullscreen)
    }

    /// 命令面板仅在未被审批、提问或插件弹层遮挡时处于活动焦点，
    /// 保证视觉置顶与按键分派严格一致（P1 · OC-07/09）。
    pub(super) fn command_palette_active(&self) -> bool {
        self.p1.command_palette.is_some()
            && self.pending_permission.is_none()
            && self.pending_ask_user.is_none()
            && self.plugins.dialog.is_none()
    }

    pub(super) fn inline_dock_active(&self) -> bool {
        self.inline_permission_dock() || self.inline_ask_dock()
    }

    fn inline_dock_rows(&self, area: Rect) -> usize {
        let max_budget = (area.height as usize)
            .saturating_sub(10)
            .max(6)
            .min(((area.height as usize) * 45 / 100).max(14));
        if self.inline_permission_dock() {
            max_budget
        } else {
            max_budget.min(12)
        }
    }

    pub(super) fn composer_rail_rows(&self) -> usize {
        self.session_share_rail().len()
            + if self.attachments.is_empty() {
                0
            } else {
                self.attachments.len() + 1
            }
    }

    pub(super) fn composer_body_rows(&self, area: Rect) -> usize {
        area.height
            .saturating_sub(2)
            .saturating_sub(self.suggestion_rows() as u16)
            .saturating_sub(self.composer_rail_rows() as u16)
            .max(1) as usize
    }

    fn sync_input_scroll(&mut self, area: Rect) {
        let width = composer_text_columns(area.width);
        let total = self.input.line_count(width);
        let body = self.composer_body_rows(area);
        let (cursor_row, _) = self.input.cursor_position(width);
        self.input_scroll = composer_viewport_scroll(total, body, cursor_row, self.input_scroll);
    }

    fn composer_rows(&self, area: Rect) -> usize {
        // The input box grows with the number of wrapped lines, up to
        // eight content rows, Claude Code style. 行首箭头前缀占 2 列，
        // 换行宽度随之收窄。
        let input_width = composer_text_columns(area.width);
        (self.input.line_count(input_width)
            + 2
            + self.composer_rail_rows()
            + self.suggestion_rows())
        .clamp(3, 14)
    }

    fn draw_modal_layer(&mut self, frame: &mut Frame, area: Rect) {
        // 统一模态压暗层（弹窗规范 2026-08-19）：所有弹窗——异步的
        // 权限/ask 与同步的选择器/编辑器——绘制前全屏叠加 DIM，只降
        // 亮度、不清内容；弹窗保持全亮。起因是真实事故：权限框与背景
        // 同亮度被当成背景忽略。不支持 faint 的终端优雅退化为仅剩
        // 边框色对比。压暗必须先于下方弹窗链绘制。
        // 仅居中模态弹窗铺全屏压暗层；底部 Inline Dock 保持上方对话清晰可读可滚动（TUI-OC-07）。
        self.dim_modal_background(frame);

        if let Some(picker) = &self.session_picker {
            let height = (picker.display_row_count() as u16 + 4).min(popup_height_cap(area));
            let picker_area = centered_rect(84, height.max(6), area);
            self.layout.modal(picker_area);
            self.editor_area = Some(picker_area);
            picker.draw(frame, picker_area, &self.layout);
        } else if let Some(picker) = &self.picker {
            // 高度=内容精确高度（行 + 空行 + 说明/图例 + 双边框）：不设
            // max 兜底——此前 max(8) 把小列表（单模型二级/短档案列表）
            // 人为撑高，钉底的说明行与内容之间出现多余空行、各级弹框
            // 观感不一（2026-08-22 用户反馈）。超高列表由 draw 内部的
            // 钉底布局裁剪内容行，说明行永不丢失。
            let height = (picker.row_count() as u16 + 4).min(popup_height_cap(area));
            // 84%：与其余弹窗统一（弹窗规范 2026-08-19）。94% 在宽终端
            // 上每边仅留 3%，视觉上与贴墙无异（用户实测报告撞墙）。
            let picker_area = centered_rect(84, height, area);
            self.layout.modal(picker_area);
            self.editor_area = Some(picker_area);
            picker.draw(frame, picker_area);
        } else if let Some(editor) = &self.editor {
            // 同上：内容精确高度（编辑器收起时也有 7 行，无需 min 兜底）。
            let height = (editor.row_count() as u16 + 4).min(popup_height_cap(area));
            // 84%：同上——选择器与编辑器是仅有的两个 94% 弹窗，统一后
            // 全部弹窗同宽族、同最小边距（POPUP_H_MARGIN 钳制兜底）。
            let editor_area = centered_rect(84, height, area);
            self.layout.modal(editor_area);
            self.editor_area = Some(editor_area);
            editor.draw(frame, editor_area);
        } else {
            self.editor_area = None;
            // 运行中也显示光标：输入框此时是 steering 编辑器；加载中
            // 输入被禁用，不显示光标（不暗示可输入）。
            if self.input_area.width > 2
                && self.input_area.height > 2
                && self.loading.is_none()
                && self.theme_picker.is_none()
            {
                let (row, column) = self.input.cursor_position(self.input_text_width());
                let body_rows = self.composer_body_rows(self.input_area);
                let visible_row = row
                    .saturating_sub(self.input_scroll)
                    .min(body_rows.saturating_sub(1));
                let attachment_offset = self.composer_rail_rows();
                let cursor_x = self.input_area.x
                    + 1
                    + COMPOSER_PAD
                    + INPUT_MARKER_WIDTH as u16
                    + column as u16;
                let cursor_y = self.input_area.y + 1 + (visible_row + attachment_offset) as u16;
                frame.set_cursor_position((cursor_x, cursor_y));
                super::draw_pipeline::note_cursor(cursor_x, cursor_y);
            }
        }

        self.draw_workbench(frame, area);
        self.draw_runtime_dialogs(frame, area);
    }

    fn dim_modal_background(&self, frame: &mut Frame) {
        let has_centered_ask = self
            .pending_ask_user
            .as_ref()
            .is_some_and(|pending| pending.plan_review.is_some() || pending.fullscreen);
        let has_centered_perm = self
            .pending_permission
            .as_ref()
            .is_some_and(|pending| pending.fullscreen);
        if has_centered_ask
            || has_centered_perm
            || self.session_picker.is_some()
            || self.picker.is_some()
            || self.editor.is_some()
            || self.info_dialog.is_some()
            || self.permission_picker.is_some()
            || self.rename_dialog.is_some()
            || self.plugins.dialog.is_some()
            || self.workbench.is_some()
            || self.theme_picker.is_some()
            || self.command_palette_active()
        {
            frame.render_widget(
                Block::default().style(Style::default().add_modifier(Modifier::DIM)),
                frame.area(),
            );
        }
    }
    fn draw_runtime_dialogs(&mut self, frame: &mut Frame, area: Rect) {
        self.draw_info_dialog(frame);
        self.draw_theme_picker(frame, area);
        self.draw_plugin_dialog(frame);
        if self.command_palette_active() {
            self.draw_command_palette(frame, area);
        }
        if let Some(picker) = &self.permission_picker {
            let current = self.current_permission_mode();
            self.layout.modal(picker.draw(frame, area, current));
        }
        if self.rename_dialog.is_some() {
            self.draw_rename_dialog(frame);
        }
        // 异步提问与审批始终位于最顶层绘制，与 handle_modal_key 的输入优先级严格一致。
        if self.pending_ask_user.is_some() {
            self.draw_ask_dialog(frame);
        }
        if self.pending_permission.is_some() {
            self.draw_permission_dialog(frame);
        }
        if !self.discovery_modal_open() {
            self.find_cursor(frame);
        }
    }

    pub(super) fn discovery_modal_open(&self) -> bool {
        self.theme_picker.is_some()
            || self.pending_permission.is_some()
            || self.pending_ask_user.is_some()
            || self.session_picker.is_some()
            || self.picker.is_some()
            || self.editor.is_some()
            || self.info_dialog.is_some()
            || self.permission_picker.is_some()
            || self.rename_dialog.is_some()
            || self.plugins.dialog.is_some()
            || self.p1.command_palette.is_some()
    }

    /// /mcp 弹窗内 `r` 刷新：从 Application 重取 MCP 状态并复位滚动
    /// （内容行数可能变化，旧滚动位不再有意义）。Application 缺席
    /// （未确权/已关闭）时保留原视图。
    pub(super) fn refresh_mcp_view(&mut self) {
        if self.native.is_some() {
            self.refresh_native_info();
            return;
        }
        let refreshed = self
            .application
            .as_ref()
            .map(|application| application.mcp_status());
        if let Some(refreshed) = refreshed {
            self.mcp_view = Some(refreshed);
        }
        if let Some(dialog) = self.info_dialog.as_mut() {
            dialog.offset = 0;
        }
    }

    /// /help 帮助弹窗（2026-08-19）：黄框 + 压暗 + 四边边距（弹窗规范
    /// 同其余弹窗）；内容按内宽折行，超出可视高度滚动（↑/↓/PgUp/PgDn），
    /// 脚注常驻提示键位与是否还有下文。滚动位与翻页步长在绘制期
    /// 记录，供按键钳制。
    ///
    /// 高度内容驱动（2026-08-19 第三轮反馈）：行数 + 边框 + 脚注，钳在
    /// 高度预算内——短内容得到小框、上下留出真实边距；只有内容超长
    /// 时才贴满预算（旧实现恒取满额高度，内容再少也是整屏框）。
    pub(super) fn draw_help_dialog(&mut self, frame: &mut Frame) {
        let area = frame.area();
        let inner_width = popup_inner_width(84, area);
        let commands = self.discovery.help_commands.clone();
        let lines = help_dialog_lines(inner_width, &commands, self.locale, self.dsh.is_some());
        let dialog = centered_rect(84, content_dialog_height(lines.len(), area), area);
        // 可视行数：内框（去边框）减空行与脚注各一行。
        let visible = modal_body_rows(dialog.height);
        let max_scroll = lines.len().saturating_sub(visible);
        self.info_scroll_max = max_scroll;
        self.info_page = visible.max(1);
        let offset = self
            .info_dialog
            .as_ref()
            .map(|dialog| dialog.offset)
            .unwrap_or(0)
            .min(max_scroll);
        let mut body: Vec<Line<'static>> = lines.into_iter().skip(offset).take(visible).collect();
        let footer = if max_scroll > 0 {
            if offset < max_scroll {
                self.locale
                    .text("tui.pgup_pgdn_scroll_more_below_esc_close")
            } else {
                self.locale.text("tui.pgup_pgdn_scroll_end_esc_close")
            }
        } else {
            self.locale.text("tui.esc_close")
        };
        // 空行钉在脚注上方（2026-08-21 统一：与其余弹窗的内容/脚注节奏
        // 一致），不占滚动内容窗口。
        body.push(Line::from(""));
        body.push(Line::from(Span::styled(
            footer.trim(),
            theme::style(theme::Role::Faint),
        )));
        self.layout.modal(dialog);
        clear_popup_with_guards(frame, dialog);
        frame.render_widget(Paragraph::new(body).block(popup_block("/help")), dialog);
    }

    /// /mcp 状态弹窗：连接概览 + 每服务器一行（名称 · 传输 · 协议 ·
    /// 版本 · 工具数）+ 失败条目（含 stderr 尾部，按内宽折行——它们是
    /// 用户来排查的正文）。骨架与 /help 相同：内容驱动高度、超预算滚
    /// 动、脚注键位（多一个 `r` 刷新）。数据是打开/刷新时缓存的
    /// `McpStatusDto`，弹窗自身不触碰会话与注册表。
    pub(super) fn draw_mcp_dialog(&mut self, frame: &mut Frame) {
        let area = frame.area();
        let inner_width = popup_inner_width(84, area);
        let view = self.mcp_view.clone().unwrap_or_default();
        let lines = mcp_dialog_lines(&view, inner_width, self.locale);
        let dialog = centered_rect(84, content_dialog_height(lines.len(), area), area);
        let visible = modal_body_rows(dialog.height);
        let max_scroll = lines.len().saturating_sub(visible);
        self.info_scroll_max = max_scroll;
        self.info_page = visible.max(1);
        let offset = self
            .info_dialog
            .as_ref()
            .map(|dialog| dialog.offset)
            .unwrap_or(0)
            .min(max_scroll);
        let mut body: Vec<Line<'static>> = lines.into_iter().skip(offset).take(visible).collect();
        let footer = if max_scroll > 0 {
            if offset < max_scroll {
                self.locale
                    .text("tui.pgup_pgdn_scroll_more_below_r_refresh_esc_close")
            } else {
                self.locale
                    .text("tui.pgup_pgdn_scroll_end_r_refresh_esc_close")
            }
        } else {
            self.locale.text("tui.r_refresh_esc_close")
        };
        // 空行钉在脚注上方（2026-08-21 统一，同 /help）。
        body.push(Line::from(""));
        body.push(Line::from(Span::styled(
            footer.trim(),
            theme::style(theme::Role::Faint),
        )));
        self.layout.modal(dialog);
        clear_popup_with_guards(frame, dialog);
        frame.render_widget(Paragraph::new(body).block(popup_block("/mcp")), dialog);
    }

    pub(super) fn draw_context_dialog(&mut self, frame: &mut Frame) {
        let area = frame.area();
        let inner_width = popup_inner_width(84, area);
        let Some(view) = self.context_view.as_ref() else {
            return;
        };
        let lines = context_dialog_lines(view, inner_width, self.locale);
        let dialog = centered_rect(84, content_dialog_height(lines.len(), area), area);
        let visible = modal_body_rows(dialog.height);
        let max_scroll = lines.len().saturating_sub(visible);
        self.info_scroll_max = max_scroll;
        self.info_page = visible.max(1);
        let offset = self
            .info_dialog
            .as_ref()
            .map(|dialog| dialog.offset)
            .unwrap_or(0)
            .min(max_scroll);
        let mut body: Vec<Line<'static>> = lines.into_iter().skip(offset).take(visible).collect();
        let footer = if max_scroll > 0 {
            if offset < max_scroll {
                self.locale
                    .text("tui.pgup_pgdn_scroll_more_below_esc_close")
            } else {
                self.locale.text("tui.pgup_pgdn_scroll_end_esc_close")
            }
        } else {
            self.locale.text("tui.esc_close")
        };
        body.push(Line::from(""));
        body.push(Line::from(Span::styled(
            footer.trim(),
            theme::style(theme::Role::Faint),
        )));
        self.layout.modal(dialog);
        clear_popup_with_guards(frame, dialog);
        frame.render_widget(Paragraph::new(body).block(popup_block("/context")), dialog);
    }

    /// /skill 列表弹窗（SC-2）：每技能一行（名称 · 来源层 · 约束 — 描述）
    /// + 发现诊断节。一次性快照（无 `r` 刷新），骨架同 /help 与 /context。
    pub(super) fn draw_skills_dialog(&mut self, frame: &mut Frame) {
        let area = frame.area();
        let inner_width = popup_inner_width(84, area);
        let Some(view) = self.skills_view.as_ref() else {
            return;
        };
        let lines = skills_dialog_lines(view, inner_width, self.locale);
        self.draw_readonly_dialog(frame, "/skill", lines);
    }

    pub(super) fn draw_content_dialog(&mut self, frame: &mut Frame) {
        let Some(view) = self.content_view.as_ref() else {
            return;
        };
        if matches!(view, ContentView::Notices) {
            self.draw_notice_dialog(frame);
            return;
        }
        let lines = view.lines(popup_inner_width(84, frame.area()), self.locale);
        self.draw_readonly_dialog(frame, view.title(), lines);
    }

    fn draw_notice_dialog(&mut self, frame: &mut Frame) {
        let area = frame.area();
        let width = popup_inner_width(84, area);
        let dialog = centered_rect(84, content_dialog_height(usize::MAX, area), area);
        let visible = modal_body_rows(dialog.height).max(1);
        let requested = self
            .info_dialog
            .as_ref()
            .map(|item| item.offset)
            .unwrap_or(0);
        let page = super::notices::page(width, requested, visible);
        self.info_scroll_max = page.total.saturating_sub(visible);
        self.info_page = visible;
        if let Some(item) = self.info_dialog.as_mut() {
            item.offset = page.offset;
        }
        let mut body: Vec<Line<'static>> = page.lines.into_iter().map(Line::from).collect();
        let footer = if self.info_scroll_max > 0 {
            if page.offset < self.info_scroll_max {
                self.locale
                    .text("tui.pgup_pgdn_scroll_more_below_esc_close")
            } else {
                self.locale.text("tui.pgup_pgdn_scroll_end_esc_close")
            }
        } else {
            self.locale.text("tui.esc_close")
        };
        body.push(Line::from(""));
        body.push(Line::from(Span::styled(
            footer.trim().to_owned(),
            theme::style(theme::Role::Faint),
        )));
        self.layout.modal(dialog);
        clear_popup_with_guards(frame, dialog);
        frame.render_widget(Paragraph::new(body).block(popup_block("/licenses")), dialog);
    }

    fn draw_info_dialog(&mut self, frame: &mut Frame) {
        let Some(dialog) = &self.info_dialog else {
            return;
        };
        match dialog.kind {
            InfoDialogKind::Help => self.draw_help_dialog(frame),
            InfoDialogKind::Mcp => self.draw_mcp_dialog(frame),
            InfoDialogKind::Context => self.draw_context_dialog(frame),
            InfoDialogKind::Skills => self.draw_skills_dialog(frame),
            InfoDialogKind::Memory
            | InfoDialogKind::Goal
            | InfoDialogKind::SubagentStatus
            | InfoDialogKind::Remote => self.draw_content_dialog(frame),
        }
    }

    fn draw_readonly_dialog(
        &mut self,
        frame: &mut Frame,
        title: &'static str,
        lines: Vec<Line<'static>>,
    ) {
        let area = frame.area();
        let dialog = centered_rect(84, content_dialog_height(lines.len(), area), area);
        let visible = modal_body_rows(dialog.height);
        let max_scroll = lines.len().saturating_sub(visible);
        self.info_scroll_max = max_scroll;
        self.info_page = visible.max(1);
        let offset = self
            .info_dialog
            .as_ref()
            .map(|dialog| dialog.offset)
            .unwrap_or(0)
            .min(max_scroll);
        let mut body: Vec<Line<'static>> = lines.into_iter().skip(offset).take(visible).collect();
        let footer = if max_scroll > 0 {
            if offset < max_scroll {
                self.locale
                    .text("tui.pgup_pgdn_scroll_more_below_esc_close")
            } else {
                self.locale.text("tui.pgup_pgdn_scroll_end_esc_close")
            }
        } else {
            self.locale.text("tui.esc_close")
        };
        let footer = if self.native_info_refreshable() {
            format!("{} · r refresh", footer.trim())
        } else {
            footer.trim().to_owned()
        };
        body.push(Line::from(""));
        body.push(Line::from(Span::styled(
            footer,
            theme::style(theme::Role::Faint),
        )));
        self.layout.modal(dialog);
        clear_popup_with_guards(frame, dialog);
        frame.render_widget(Paragraph::new(body).block(popup_block(title)), dialog);
    }

    /// ask-user 对话框：问题原文 + 选项列表（视口自动跟随当前高亮项）+ 钉底脚注。
    /// 超出高度时支持 PgUp/PgDn 翻阅长题干，或 Ctrl+F 切换居中大框。
    pub(super) fn draw_ask_dialog(&mut self, frame: &mut Frame) {
        if self
            .pending_ask_user
            .as_ref()
            .is_some_and(|pending| pending.plan_review.is_some())
        {
            self.draw_plan_review(frame);
            return;
        }
        let dock_area = self.p1.dock_area;
        let locale = self.locale;
        let Some(pending) = self.pending_ask_user.as_mut() else {
            return;
        };
        let area = frame.area();
        let docked = !pending.fullscreen && dock_area.width > 0 && dock_area.height > 0;
        let dialog = if docked {
            dock_area
        } else if pending.fullscreen {
            centered_rect(84, popup_height_cap(area), area)
        } else {
            centered_rect(
                72,
                12_u16
                    .saturating_add(modal_v_pad())
                    .min(popup_height_cap(area)),
                area,
            )
        };
        let inner_width = dialog.width.saturating_sub(2 + 2 * modal_h_pad()) as usize;
        let visible = modal_inner_rows(dialog.height);
        let (body_lines, focus_range) = build_ask_body_lines(pending, inner_width, locale);
        pending.selected_line = focus_range.map(|(start, _)| start);
        let body_visible = visible.saturating_sub(2).max(1);
        let max_scroll = body_lines.len().saturating_sub(body_visible);
        pending.max_scroll = max_scroll;
        pending.page_size = body_visible;
        if pending.follow_selection
            && let Some((sel_start, sel_end)) = focus_range
        {
            pending.scroll = keep_range_in_view(pending.scroll, body_visible, sel_start, sel_end);
        }
        pending.scroll = pending.scroll.min(max_scroll);
        let mut spans: Vec<Line<'static>> = body_lines
            .into_iter()
            .skip(pending.scroll)
            .take(body_visible)
            .collect();
        let footer = if pending.custom.is_some() {
            locale.text("tui.enter_send_esc_back_decline")
        } else {
            locale.text("tui.select_enter_confirm_c_custom_esc_decline")
        };
        if visible >= 2 {
            spans.push(Line::from(""));
            spans.push(Line::from(Span::styled(
                footer,
                theme::style(theme::Role::Faint),
            )));
        }
        if docked {
            self.layout.modal(dialog);
            frame.render_widget(Clear, dialog);
        } else {
            self.layout.modal(dialog);
            clear_popup_with_guards(frame, dialog);
        }
        frame.render_widget(
            Paragraph::new(spans).block(popup_block(locale.text("tui.question"))),
            dialog,
        );
    }

    pub(super) fn draw_permission_dialog(&mut self, frame: &mut Frame) {
        let queue_total = self.permission_queue_len();
        let dock_area = self.p1.dock_area;
        let locale = self.locale;
        let Some(pending) = self.pending_permission.as_mut() else {
            return;
        };
        let area = frame.area();
        let docked = !pending.fullscreen && dock_area.width > 0 && dock_area.height > 0;
        let (argument_width, max_dialog_height) =
            permission_review_dimensions(docked, dock_area, area);
        let title = permission_dialog_title(queue_total, locale);
        let mut lines = if docked {
            permission_dock_headers(&pending.request, locale)
        } else {
            permission_headers(&pending.request, locale)
        };
        let (argument_lines, escalation_hint, escalation_rows, reject_rows) =
            permission_review_content(pending, argument_width, locale);
        let available = (max_dialog_height as usize).saturating_sub(
            lines.len()
                + permission_chrome_rows(
                    pending.fullscreen,
                    argument_lines.len(),
                    argument_width,
                    locale,
                )
                + escalation_rows
                + reject_rows,
        );
        if available == 0 || argument_width < 8 {
            seal_unreadable_permission(pending, argument_lines.len());
            self.layout.close.set(Rect::default());
            render_compact_permission_warning(frame, area, dock_area, docked, &title, locale);
            return;
        }
        page_permission_arguments(
            pending,
            &mut lines,
            argument_lines,
            &escalation_hint,
            argument_width,
            available,
            locale,
        );

        let dialog = if docked {
            dock_area
        } else {
            let height = modal_outer_height(lines.len() as u16, max_dialog_height);
            centered_rect(84, height.max(10), area)
        };
        self.layout.modal(dialog);
        if !docked {
            clear_popup_with_guards(frame, dialog);
        } else {
            frame.render_widget(Clear, dialog);
        }
        let warning = matches!(pending.request.effect, crate::ToolEffect::Destructive)
            || !pending.escalations.is_empty();
        frame.render_widget(
            Paragraph::new(lines).block(popup::modal_block(&title, warning)),
            dialog,
        );
    }

    /// /rename 弹框：预填的 InputBuffer + 真实光标（与主输入框同一套
    /// 换行/光标算法，坐标天然一致）。行由 `visual_rows` 预折——不用
    /// Paragraph 的 wrap，保证光标列与显示列可换算。
    pub(super) fn draw_rename_dialog(&self, frame: &mut Frame) {
        let Some(dialog) = &self.rename_dialog else {
            return;
        };
        let area = frame.area();
        let inner_width = popup_inner_width(72, area);
        let mut lines: Vec<Line<'static>> = dialog
            .buffer
            .visual_rows(inner_width)
            .into_iter()
            .map(Line::from)
            .collect();
        lines.push(Line::from(""));
        // 脚注键位说明用 Faint 灰——与 /help /mcp /perm 弹窗统一
        //（2026-08-19 用户反馈：Bold 亮白与其他弹窗脚注不一致）。
        lines.push(Line::from(Span::styled(
            self.locale.text("tui.enter_rename_esc_cancel"),
            theme::style(theme::Role::Faint),
        )));
        let height = modal_outer_height(lines.len() as u16, popup_height_cap(area));
        // 高度 = 内容精确高度（输入行 + 空行 + 脚注 + 双边框）——旧的
        // `.max(6)` 最小高在单行输入时多出一行空行（2026-08-23 负责人
        // 报 bug）；多行输入随行数自然长高。
        let dialog_area = centered_rect(72, height, area);
        self.layout.modal(dialog_area);
        clear_popup_with_guards(frame, dialog_area);
        frame.render_widget(
            Paragraph::new(lines).block(popup_block("/rename")),
            dialog_area,
        );
        // popup_block：边框 1 列 + 水平 padding 1 列。
        let (row, column) = dialog.buffer.cursor_position(inner_width);
        let visible_rows = modal_inner_rows(dialog_area.height);
        let row = row.min(visible_rows.saturating_sub(1));
        let cursor_x = dialog_area.x + 1 + modal_h_pad() + column as u16;
        let cursor_y = dialog_area.y + 1 + modal_v_pad() + row as u16;
        frame.set_cursor_position((cursor_x, cursor_y));
        super::draw_pipeline::note_cursor(cursor_x, cursor_y);
    }

    pub(super) fn draw_header(&self, frame: &mut Frame, area: Rect) {
        // 数据源参数化（§2.1）：standalone 走 config 且保持裸 CLAT；
        // native/dsh 复用绿实心在线、红空心离线的唯一视觉语法。
        let connecting = self.dsh.is_none() && self.dsh_connect.is_some();
        let (prefix, second_line, model, level): (
            Vec<Span<'static>>,
            String,
            String,
            Option<String>,
        ) = if let Some(dsh) = self.dsh.as_ref() {
            let prefix = dsh_header_prefix(dsh);
            (
                prefix,
                abbreviate_home(std::path::Path::new(dsh.cwd().as_str())),
                dsh.model_label.clone(),
                // 档位段（档位接入 2026-08-23）：宿主 adapter 自有词汇的
                // 展示名（efforts 表解析；无档位 → None 隐藏段）。
                dsh.effort_display(),
            )
        } else if connecting {
            (
                vec![
                    Span::styled("CLAT", theme::style(theme::Role::Bold)),
                    Span::styled(" ○ dsh", theme::style(theme::Role::Error)),
                ],
                abbreviate_home(self.project.root()),
                "dsh web".to_owned(),
                None,
            )
        } else {
            let (model, level) = if self.model_ready() {
                let name = match self.config.preset.as_deref().and_then(preset_by_id) {
                    // 预设模型的 name 与 model id 重复（仅大小写不同），只展示名称。
                    Some(preset) => preset.name.to_owned(),
                    None => format!("{} · {}", self.config.protocol, self.config.model),
                };
                (name, self.display_thinking_level().map(str::to_owned))
            } else {
                (
                    self.locale.text("tui.not_configured_model").to_owned(),
                    None,
                )
            };
            let prefix = match self.native_online() {
                Some(online) => vec![
                    Span::styled("CLAT", theme::style(theme::Role::Bold)),
                    Span::styled(
                        if online { " ● host" } else { " ○ host" },
                        theme::style(if online {
                            theme::Role::Success
                        } else {
                            theme::Role::Error
                        }),
                    ),
                ],
                None => vec![Span::styled("CLAT", theme::style(theme::Role::Bold))],
            };
            (prefix, abbreviate_home(self.project.root()), model, level)
        };
        let header = HeaderModel {
            model: model.as_str(),
            level: level.as_deref(),
            image_input: self.dsh.is_none()
                && !connecting
                && self.config.capabilities.accepts_image_input(),
        };
        self.draw_top_line(frame, area, prefix, second_line, &header);
    }

    pub(super) fn draw_conversation(&mut self, frame: &mut Frame, area: Rect) {
        self.conversation
            .set_rounds_context(self.conversation_has_more);
        self.draw_conversation_body(frame, area);
    }

    fn draw_conversation_body(&mut self, frame: &mut Frame, area: Rect) {
        let inner = area;
        let indicator_rows = self.conversation_indicator_rows() as u16;
        let content_area = Rect {
            x: inner.x,
            y: inner.y.saturating_add(indicator_rows),
            width: inner.width,
            height: inner.height.saturating_sub(indicator_rows),
        };
        // 空会话：LOGO 欢迎页接管会话区（启动 / `/new` / `/clear` 后的
        // 起步画面）。0 行内容与画面一致——无滚动、无选区映射。
        if self.conversation.is_empty() {
            self.conversation_start = 0;
            self.conversation_rows = 0;
            self.layout.block_hits.clear();
            self.layout.scroll_track = None;
            self.layout.copy_button = None;
            self.layout.enlarge_button = None;
            self.layout.body = content_area;
            self.draw_history_indicator(frame, inner);
            draw_welcome(
                frame,
                content_area,
                self.render_version(),
                self.locale,
                self.welcome_time(),
            );
            self.draw_dsh_banner(frame, area);
            return;
        }
        let inner_width = conversation_wrap_width(area);
        let total = self.conversation_total_lines(inner_width);
        let visible = content_area.height as usize;
        let max_start = total.saturating_sub(visible);
        let start = max_start.saturating_sub(self.conversation_scroll_from_bottom.min(max_start));
        // 记录视口信息，供鼠标事件把屏幕坐标映射回内容行。
        self.conversation_start = start;
        self.conversation_rows = total;
        // 每帧只克隆视口行（G3：O(viewport) 取代 O(历史) 全量 clone）。
        let mut visible_lines =
            self.conversation
                .visible_lines(start, visible, inner_width, self.card_visibility);
        self.decorate_transcript(start, &mut visible_lines);
        self.layout.body = content_area;
        self.draw_history_indicator(frame, inner);
        let spans = self
            .conversation
            .block_spans(inner_width, self.card_visibility);
        self.paint_viewport(frame, content_area, start, &visible_lines, &spans);
        self.paint_rails(frame, content_area, start);
        if !self.viewer_active() {
            self.paint_scrollbar(frame, content_area, total, start);
        } else {
            self.layout.scroll_track = None;
            self.layout.scrollbar_drag = false;
        }
        let pinned = self.draw_navigation(frame, content_area, start);
        self.paint_block_chrome(frame, content_area, start, pinned, &spans);
        if !self.discovery_modal_open()
            && self.workbench.is_none()
            && self.layout.viewer.is_none()
            && self.discovery.picker.is_none()
            && !self.p1.file_picker.open
        {
            self.queue_transcript_links(
                &spans,
                content_area,
                start,
                &visible_lines,
                usize::from(pinned),
            );
        }
        self.layout.body.y += pinned;
        self.layout.body.height -= pinned;
        self.draw_dsh_banner(frame, area);
    }

    fn queue_transcript_links(
        &self,
        spans: &[super::scrollback::BlockSpan],
        area: Rect,
        start: usize,
        lines: &[Line<'static>],
        skip: usize,
    ) {
        for span in spans.iter().filter(|span| {
            span.end > start && span.start < start + lines.len() && span.key & 1 == 0
        }) {
            self.conversation.queue_block_links(span, start, area, skip);
            if let Some(row) = span.start.checked_sub(start).filter(|r| *r >= skip)
                && let Some(path) = self.conversation.file_target(span.index)
            {
                super::osc8::queue_path(area, row, &lines[row], &self.project.root().join(path));
            }
        }
    }

    fn paint_viewport(
        &self,
        frame: &mut Frame,
        area: Rect,
        start: usize,
        lines: &[Line<'static>],
        spans: &[super::scrollback::BlockSpan],
    ) {
        let mut offset = 0;
        let mut entries = spans.iter().skip_while(|s| s.end <= start).peekable();
        while offset < lines.len() {
            let row = start + offset;
            let span = entries.peek().copied().filter(|s| s.start <= row);
            let next = span.map_or_else(
                || entries.peek().map_or(start + lines.len(), |s| s.start),
                |s| s.end,
            );
            let end = (next - start).min(lines.len());
            let block = self.conversation.viewport_block(span, &lines[offset..end]);
            let left = area.x.min(2);
            let rect = Rect::new(
                area.x - left,
                area.y + offset as u16,
                area.width + left,
                (end - offset) as u16,
            );
            super::scrollback::paint_block(frame.buffer_mut(), rect, &block, 1);
            if span.is_some() {
                entries.next();
            }
            offset = end;
        }
    }

    fn paint_scrollbar(&mut self, frame: &mut Frame, content: Rect, total: usize, start: usize) {
        let area = Rect {
            x: frame.area().right().saturating_sub(1),
            width: u16::from(frame.area().width > 0),
            ..content
        };
        let visible = usize::from(area.height);
        self.layout.scroll_track = Some(chrome::ScrollTrack {
            area,
            total,
            visible,
        });
        let max_start = total.saturating_sub(visible);
        super::subcell_scrollbar::paint(
            frame.buffer_mut(),
            area,
            total,
            visible,
            start,
            start == max_start,
        );
    }

    fn paint_block_chrome(
        &mut self,
        frame: &mut Frame,
        content: Rect,
        start: usize,
        pinned: u16,
        spans: &[super::scrollback::BlockSpan],
    ) {
        self.layout.block_hits.clear();
        self.layout.copy_button = None;
        self.layout.enlarge_button = None;
        // 避开顶部 Sticky 区域，避免被遮挡块的首行按钮和热区抢占 Sticky 点击。
        let Some((visible, visible_start)) = visible_chrome_window(content, start, pinned) else {
            return;
        };
        for span in spans {
            let Some(clipped) = super::scrollback::clip_block(span, visible, visible_start) else {
                continue;
            };
            let mut hit = clipped.rect;
            let gutter = hit.x.min(2);
            hit.x -= gutter;
            hit.width += gutter;
            self.layout.block_hits.push((span.key, hit));
            if self.layout.block_focus == Some(span.key) {
                let outer = super::scrollback::HorizontalLayout::new(hit, 1)
                    .selection_area()
                    .intersection(frame.area());
                self.paint_focused_block(
                    frame,
                    &super::scrollback::ClippedBlock {
                        rect: outer,
                        ..clipped
                    },
                );
            }
        }
    }

    fn paint_focused_block(
        &mut self,
        frame: &mut Frame,
        clipped: &super::scrollback::ClippedBlock,
    ) {
        let chrome = super::scrollback::paint(
            frame.buffer_mut(),
            clipped.rect,
            true,
            clipped.crop_top,
            clipped.crop_bottom,
            self.layout.pointer,
        );
        if clipped.crop_top {
            return;
        }
        self.layout.copy_button = Some(chrome.copy);
        self.layout.enlarge_button = chrome.enlarge;
    }

    fn paint_rails(&mut self, frame: &mut Frame, content_area: Rect, start: usize) {
        let visible = content_area.height as usize;
        for (dy, span) in self.conversation.accent_rails(
            start,
            visible,
            self.card_visibility,
            self.animation_tick(),
        ) {
            frame.render_widget(
                span,
                Rect::new(
                    content_area.x.saturating_sub(2),
                    content_area.y + dy as u16,
                    2,
                    1,
                ),
            );
        }
    }

    fn decorate_transcript(&mut self, start: usize, visible_lines: &mut [Line<'static>]) {
        self.highlight_find_match(visible_lines, start);
        // 会话选区按内容行号高亮，滚动后依然正确。
        if let Some((from, to)) = self
            .selection
            .filter(|selection| {
                selection.kind == SelectionKind::Conversation && !selection.is_empty()
            })
            .map(|selection| selection.ordered())
        {
            for (offset, line) in visible_lines.iter_mut().enumerate() {
                let row = start + offset;
                if row < from.row || row > to.row {
                    continue;
                }
                let highlight_from = if row == from.row { from.col } else { 0 };
                let highlight_to = if row == to.row { to.col } else { usize::MAX };
                *line = highlight_line(line, highlight_from, highlight_to);
            }
        }
    }
    fn draw_history_indicator(&self, frame: &mut Frame, inner: Rect) {
        if self.conversation_indicator_rows() == 0 || inner.height == 0 {
            return;
        }
        let text = if self.conversation_history_loading {
            self.locale.text("tui.loading_earlier_messages")
        } else if self.conversation_has_more {
            self.locale.text("tui.scroll_up_for_earlier_messages")
        } else {
            self.locale.text("tui.start_of_conversation")
        };
        frame.render_widget(
            Paragraph::new(Span::styled(text, theme::style(theme::Role::Faint))),
            Rect { height: 1, ..inner },
        );
    }

    /// dsh 断线/重连中/流错误通知条（§2.2）：会话区顶部第一内行，
    /// Error 角色同族样式——渲染层叠加而非会话 item（零新组件红线），
    /// 空会话（欢迎页）路径同样可见。
    fn draw_dsh_banner(&self, frame: &mut Frame, area: Rect) {
        if let Some(banner) = self.dsh.as_ref().and_then(|dsh| dsh.banner.as_ref()) {
            let row = Rect {
                x: area.x + 1,
                y: area.y + 1,
                width: area.width.saturating_sub(2),
                height: 1,
            };
            frame.render_widget(
                Paragraph::new(Span::styled(
                    format!(" ⚠ {} ", banner.render(self.locale)),
                    theme::style(theme::Role::Error),
                )),
                row,
            );
        }
    }

    /// 内容总行数（含分隔空行）；模型内建逐 item 渲染缓存（G3）。
    pub(super) fn conversation_total_lines(&mut self, width: usize) -> usize {
        self.conversation.ensure_rendered(width);
        self.conversation.total_lines(self.card_visibility)
    }

    fn input_block(&self) -> Block<'static> {
        let title =
            self.append_upgrade_title_hint(self.suggestion_input_title(self.input_notice()));
        let mut block = Block::default().borders(Borders::ALL);
        if !title.spans.is_empty() {
            block = block.title_top(title);
        }
        let metadata = self.input_metadata();
        if self.input.text().contains('\n') && self.input_area.width >= 60 {
            let multiline = Line::from(format!(" {} ", self.locale.text("tui.composer_multiline")))
                .style(theme::chrome_caption(self.composer_caption_focused()));
            if multiline.width() + metadata.width() + 2 <= usize::from(self.input_area.width) {
                block = block.title_bottom(multiline);
            }
        }
        if !metadata.spans.is_empty() {
            block = block.title_bottom(self.composer_edge_caption(metadata));
        }
        self.composer_chrome(block)
    }

    fn input_notice(&self) -> &'static str {
        let local = self.application.as_ref().filter(|_| self.dsh.is_none());
        if local.is_some_and(|app| app.session_is_legacy_read_only()) {
            self.locale.text("tui.conversation_read_only_legacy_update")
        } else if local.is_some_and(|app| app.session_is_read_only()) {
            self.locale.text("tui.conversation_read_only_v4_new")
        } else if self.running {
            if self.dsh.is_some() {
                self.locale.text("tui.running_enter_steers_esc_cancels")
            } else {
                self.locale
                    .text("tui.running_enter_steers_esc_recalls_queued_then_cancels")
            }
        } else {
            ""
        }
    }

    fn input_metadata(&self) -> Line<'static> {
        let model = self
            .dsh
            .as_ref()
            .map(|d| d.model_label.as_str())
            .unwrap_or(&self.config.model);
        let effort = if let Some(dsh) = &self.dsh {
            dsh.effort_display()
        } else {
            self.display_thinking_level().map(str::to_owned)
        };
        let mut badges = Vec::new();
        if !model.is_empty() {
            badges.push(Span::styled(
                format!(" {model} "),
                theme::style(theme::Role::ModelAccent),
            ));
        }
        if let Some(level) = effort {
            let prefix = if badges.is_empty() { " " } else { "· " };
            badges.push(Span::styled(
                format!("{prefix}{level} "),
                theme::style(theme::Role::Dim),
            ));
        }
        if let Some(permission) = self.input_permission_badge() {
            let style = permission.style;
            badges.extend(permission.spans.into_iter().map(|mut span| {
                span.style = style.patch(span.style);
                span
            }));
        }
        Line::from(badges)
    }
    fn input_permission_badge(&self) -> Option<Line<'static>> {
        if let Some(badge) = self.native_permission_badge() {
            Some(badge)
        } else if let Some(dsh) = &self.dsh {
            dsh.preset.as_ref().map(|preset| {
                let style = if preset == "danger-full-access" {
                    theme::style(theme::Role::Warning)
                } else {
                    theme::style(theme::Role::Faint)
                };
                let label = dsh_preset_label_localized(preset, self.locale);
                Line::from(format!(" {label} ")).style(style)
            })
        } else if let Some(application) = self.application.as_ref() {
            let mode = application.permission_mode();
            let style = if mode == PermissionMode::FullAccess {
                theme::style(theme::Role::Warning)
            } else {
                theme::style(theme::Role::Faint)
            };
            let mut spans = vec![Span::styled(" ", style)];
            if application
                .goal()
                .ok()
                .flatten()
                .is_some_and(|goal| goal.armed)
            {
                spans.push(Span::styled(
                    self.locale.text("web.goal"),
                    theme::style(theme::Role::GoalBadge),
                ));
                spans.push(Span::styled(" · ", theme::style(theme::Role::Faint)));
            }
            if application.plan_mode_active() {
                spans.push(Span::styled(
                    self.locale
                        .text(if application.builtin_available("builtin.plan_mode") {
                            "web.plan"
                        } else {
                            "extension.retained_plan_label"
                        }),
                    theme::style(theme::Role::PlanBadge),
                ));
                spans.push(Span::styled(" · ", theme::style(theme::Role::Faint)));
            }
            let label = self.locale.text(match mode {
                PermissionMode::ReadOnly => "web.read_only",
                PermissionMode::ProjectWrite => "web.project_write",
                PermissionMode::FullAccess => "web.full_access",
            });
            spans.push(Span::styled(format!("{label} "), style));
            Some(Line::from(spans))
        } else {
            None
        }
    }

    pub(super) fn draw_input(&self, frame: &mut Frame, area: Rect) {
        let width = composer_text_columns(area.width);
        let mut lines = self.composer_lines(area, width);
        let preview = self.suggestion_lines(width);
        if !preview.is_empty() {
            let available = area.height.saturating_sub(2) as usize;
            let body = available.saturating_sub(preview.len());
            lines.truncate(body);
            lines.resize(body, Line::from(""));
            lines.extend(preview);
        }
        frame.render_widget(
            Paragraph::new(Text::from(lines)).block(self.input_block()),
            area,
        );
    }

    fn composer_lines(&self, area: Rect, width: usize) -> Vec<Line<'static>> {
        // 输入框与聊天记录的用户消息同款排版：首行 `❯ ` 前缀，续行
        // 两个空格保持等宽左缩进，超 14 行按 `input_scroll` 视口切片。
        let body_rows = self.composer_body_rows(area);
        let selection = self
            .selection
            .filter(|selection| selection.kind == SelectionKind::Input && !selection.is_empty())
            .map(|selection| selection.ordered());
        let text_lines: Vec<Line<'static>> = self
            .input
            .visual_rows(width)
            .into_iter()
            .enumerate()
            .skip(self.input_scroll)
            .take(body_rows)
            .map(|(global_row, row)| {
                let prefix = if global_row == 0 {
                    glyphs::prompt_arrow()
                } else {
                    "  "
                };
                let mut spans = vec![Span::styled(
                    prefix,
                    Style::default()
                        .fg(theme::current().accent_user)
                        .add_modifier(Modifier::BOLD),
                )];
                spans.extend(self.input.styled_row(width, global_row, &row));
                let line = Line::from(spans);
                match selection {
                    Some((from, to)) if global_row >= from.row && global_row <= to.row => {
                        let highlight_from = if global_row == from.row {
                            from.col + INPUT_MARKER_WIDTH
                        } else {
                            0
                        };
                        let highlight_to = if global_row == to.row {
                            to.col.saturating_add(INPUT_MARKER_WIDTH)
                        } else {
                            usize::MAX
                        };
                        highlight_line(&line, highlight_from, highlight_to)
                    }
                    _ => line,
                }
            })
            .collect();
        let mut lines = self.session_share_rail();
        lines.extend(self.attachment_rail());
        lines.extend(text_lines);
        lines
    }

    fn attachment_rail(&self) -> Vec<Line<'static>> {
        if self.attachments.is_empty() {
            return Vec::new();
        }
        let mut rail = self
            .attachments
            .rows_localized(self.locale)
            .map(|row| Line::from(Span::styled(row, theme::style(theme::Role::Faint))))
            .collect::<Vec<_>>();
        rail.push(Line::from(Span::styled(
            self.locale.render(
                &UiMessage::new(
                    "tui.message_value_image_s_value_source_value_visual_tokens_image_remove_move",
                )
                .arg("value1", (self.attachments.len()).to_string())
                .arg(
                    "value2",
                    (crate::tui::attachments::human_bytes(self.attachments.total_source_bytes()))
                        .to_string(),
                )
                .arg(
                    "value3",
                    (self.attachments.total_estimated_tokens()).to_string(),
                ),
            ),
            theme::style(theme::Role::Faint),
        )));
        rail
    }

    fn draw_status_bar(&self, frame: &mut Frame, area: Rect, _tick: u64) {
        let segments = if self.dsh.is_some() {
            self.dsh_status_segments()
        } else if self.native.is_some() {
            self.native_status_segments()
        } else {
            status_suffix_segments_localized(
                &self.config,
                &self.balance,
                current_route_usage(&self.usage_routes, &self.config),
                self.last_turn_usage.as_ref(),
                self.locale,
            )
        };
        let budget = area.width.saturating_sub(MIN_STATUS_LEFT + 2) as usize;
        let suffix = self.context_suffix(&segments, budget);
        if suffix.spans.is_empty() {
            frame.render_widget(Paragraph::new(self.status_left(area.width as usize)), area);
            return;
        }
        let suffix_width = suffix.width() as u16;
        let status_width = area.width.saturating_sub(suffix_width + 2);
        let columns = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Length(status_width), Constraint::Min(0)])
            .split(area);
        frame.render_widget(
            Paragraph::new(self.status_left(status_width as usize)).wrap(Wrap { trim: false }),
            columns[0],
        );
        frame.render_widget(Paragraph::new(suffix).right_aligned(), columns[1]);
    }

    fn status_left(&self, width: usize) -> Line<'static> {
        if self.loading.is_some()
            || (self.status_until.is_some() && self.status != self.default_status)
        {
            let mut line = Line::from(self.status.clone());
            if let Some(summary) = self.next_turn_summary() {
                line.spans.push(Span::raw(format!(" · {summary}")));
            }
            return line;
        }
        if let Some(summary) = self.next_turn_summary() {
            return Line::from(summary);
        }
        let locale = self.locale;
        let context = self.shortcut_context();
        super::shortcuts_bar::shortcuts_line(
            context,
            context == super::shortcuts_bar::ShortcutContext::Composer
                && self.show_suggestion_shortcut(),
            move |key| super::shortcuts_bar::localized_label(locale, key),
            width,
        )
    }

    fn shortcut_context(&self) -> super::shortcuts_bar::ShortcutContext {
        if self.running {
            super::shortcuts_bar::ShortcutContext::Running
        } else if self.layout.block_focus.is_some() {
            super::shortcuts_bar::ShortcutContext::Block
        } else {
            super::shortcuts_bar::ShortcutContext::Composer
        }
    }
}

struct RestoreCompact(bool);

impl Drop for RestoreCompact {
    fn drop(&mut self) {
        popup::COMPACT.set(self.0);
    }
}

fn page_permission_arguments(
    pending: &mut PendingPermission,
    lines: &mut Vec<Line<'static>>,
    argument_lines: Vec<Line<'static>>,
    escalation_hint: &str,
    argument_width: usize,
    available: usize,
    locale: LocaleContext,
) {
    if pending
        .review_width
        .is_some_and(|prev| prev != argument_width)
    {
        pending.argument_scroll = 0;
        pending.reviewed_through = 0;
        pending.reviewed_to_end = false;
    }
    pending.review_width = Some(argument_width);
    pending.argument_page_size = available;
    pending.argument_line_count = argument_lines.len();
    let max_scroll = argument_lines.len().saturating_sub(available);
    pending.argument_scroll = pending.argument_scroll.min(max_scroll);
    let start = pending.argument_scroll;
    let shown = argument_lines.len().saturating_sub(start).min(available);
    lines.extend(argument_lines.into_iter().skip(start).take(shown));
    let end = start + shown;
    pending.reviewed_through = advance_reviewed_through(pending.reviewed_through, start, end);
    pending.reviewed_to_end = pending.reviewed_through >= pending.argument_line_count;
    append_permission_footer(
        lines,
        pending,
        start,
        end,
        escalation_hint,
        argument_width,
        locale,
    );
}

fn seal_unreadable_permission(pending: &mut PendingPermission, argument_count: usize) {
    pending.argument_page_size = 0;
    pending.argument_line_count = argument_count;
    pending.reviewed_through = 0;
    pending.reviewed_to_end = false;
    pending.review_width = None;
}

fn permission_chrome_rows(
    fullscreen: bool,
    argument_count: usize,
    argument_width: usize,
    locale: LocaleContext,
) -> usize {
    let width = permission_hint_width(argument_width);
    let hint_extra =
        permission_hint_rows(fullscreen, argument_count, argument_width, locale).saturating_sub(1);
    let action_extra = permission_action_rows(locale, width).saturating_sub(1);
    5 + hint_extra + action_extra + usize::from(modal_v_pad())
}

fn permission_hint_rows(
    fullscreen: bool,
    argument_count: usize,
    argument_width: usize,
    locale: LocaleContext,
) -> usize {
    let count = argument_count.max(1).to_string();
    let progress = locale.render(
        &UiMessage::new("tui.message_arguments_lines_value_value_of_value_pgup_pgdn_home_end")
            .arg("value1", count.clone())
            .arg("value2", count.clone())
            .arg("value3", count),
    );
    let mode = if fullscreen {
        locale.text("tui.permission_dock_hint")
    } else {
        locale.text("tui.permission_fullscreen_hint")
    };
    wrap_keeping_phrases(
        &format!("{progress} · {mode}"),
        permission_hint_width(argument_width),
    )
    .len()
    .max(1)
}

fn permission_action_rows(locale: LocaleContext, width: usize) -> usize {
    let allow = format!(
        "{} · {}",
        locale.text("tui.enter_y_allow_esc_n_deny"),
        locale.text("tui.permission_reject_reason_hint"),
    );
    let review = format!(
        "{} · {}",
        locale.text("tui.review_through_the_final_line_to_enable_allow_esc_n_deny"),
        locale.text("tui.permission_reject_reason_hint"),
    );
    wrap_keeping_phrases(&allow, width)
        .len()
        .max(wrap_keeping_phrases(&review, width).len())
        .max(1)
}

fn permission_hint_width(argument_width: usize) -> usize {
    argument_width.saturating_add(2).max(1)
}

/// 在 ` · ` 处折行，避免把 `Ctrl+F dock` 这类键位拆到两行。
fn wrap_keeping_phrases(text: &str, width: usize) -> Vec<String> {
    if width == 0 || UnicodeWidthStr::width(text) <= width {
        return vec![text.to_owned()];
    }
    let mut rows = Vec::new();
    let mut current = String::new();
    for (index, phrase) in text.split(" · ").enumerate() {
        let piece = if index == 0 {
            phrase.to_owned()
        } else {
            format!(" · {phrase}")
        };
        let piece_width = UnicodeWidthStr::width(piece.as_str());
        if current.is_empty() {
            if piece_width <= width {
                current = piece;
            } else {
                rows.extend(wrap_text(&piece, width));
            }
            continue;
        }
        let joined = UnicodeWidthStr::width(current.as_str()) + piece_width;
        if joined <= width {
            current.push_str(&piece);
            continue;
        }
        rows.push(std::mem::take(&mut current));
        let bare = piece.trim_start_matches(" · ");
        if UnicodeWidthStr::width(bare) <= width {
            current = bare.to_owned();
        } else {
            rows.extend(wrap_text(bare, width));
        }
    }
    if !current.is_empty() {
        rows.push(current);
    }
    if rows.is_empty() {
        vec![text.to_owned()]
    } else {
        rows
    }
}

fn permission_review_dimensions(docked: bool, dock_area: Rect, area: Rect) -> (usize, u16) {
    let target_width = if docked {
        dock_area.width
    } else {
        centered_rect(84, popup_height_cap(area), area).width
    };
    let argument_width = target_width
        .saturating_sub(2 + 2 * modal_h_pad() + 2)
        .max(1) as usize;
    let max_dialog_height = if docked {
        dock_area.height
    } else {
        popup_height_cap(area).min(area.height.saturating_sub(2))
    };
    (argument_width, max_dialog_height)
}

fn permission_review_content(
    pending: &PendingPermission,
    argument_width: usize,
    locale: LocaleContext,
) -> (Vec<Line<'static>>, String, usize, usize) {
    let argument_lines = permission_argument_lines(&pending.request, argument_width, locale);
    let escalation_hint = permission_escalation_hint(&pending.escalations, locale);
    let escalation_rows = if escalation_hint.is_empty() {
        0
    } else {
        escalation_hint.lines().count()
    };
    let reject_rows = usize::from(pending.reject_input.is_some()) * 2;
    (
        argument_lines,
        escalation_hint,
        escalation_rows,
        reject_rows,
    )
}

fn permission_headers(request: &PermissionRequest, locale: LocaleContext) -> Vec<Line<'static>> {
    let mut lines = vec![
        Line::from(Span::styled(
            locale.text("tui.permission_required"),
            theme::style(theme::Role::Bold),
        )),
        Line::from(""),
        Line::from(
            locale.render(&UiMessage::new("tui.message_tool_value").arg_message(
                "value1",
                clat_core::client_ports::presentation::tool_action(&request.tool),
            )),
        ),
        Line::from(
            locale.render(&UiMessage::new("tui.message_effect_value").arg_message(
                "value1",
                clat_core::client_ports::presentation::tool_effect(request.effect),
            )),
        ),
        Line::from(
            locale.render(
                &UiMessage::new("tui.message_reason_value").arg(
                    "value1",
                    request
                        .reason_presentation()
                        .map_or_else(|| request.reason.clone(), |reason| locale.render(&reason)),
                ),
            ),
        ),
    ];
    // 危险字段摘要：参数的顶层键全部列出，一眼可见隐藏在长
    // JSON 深处的 command/path/url 等目标——批准前不可错过。
    if let Some(keys) = top_level_argument_keys(&request.arguments, locale) {
        lines.push(Line::from(locale.render(
            &UiMessage::new("tui.message_fields_value").arg("keys", (keys).to_string()),
        )));
    }
    lines
}

fn custom_question_option(selected: bool, locale: LocaleContext, width: usize) -> Line<'static> {
    let marker = if selected {
        glyphs::choose("▏ ", "│ ")
    } else {
        "  "
    };
    Line::from(vec![
        Span::styled(
            marker,
            theme::style(if selected {
                theme::Role::Selected
            } else {
                theme::Role::Faint
            }),
        ),
        Span::styled(
            popup::fit_display_width(
                locale.text("tui.type_a_custom_answer"),
                width.saturating_sub(2),
            ),
            theme::style(theme::Role::Italic),
        ),
    ])
    .style(if selected {
        theme::current().selection()
    } else {
        Style::default()
    })
}

fn dsh_header_prefix(dsh: &DshState) -> Vec<Span<'static>> {
    let marker = if dsh.connected {
        " ● dsh"
    } else {
        " ○ dsh"
    };
    let role = if dsh.connected {
        theme::Role::Success
    } else {
        theme::Role::Error
    };
    let mut prefix = vec![
        Span::styled("CLAT", theme::style(theme::Role::Bold)),
        Span::styled(marker, theme::style(role)),
    ];
    // 词汇违规徽标（§2.2，INV-D8 呈现）：标题栏追加 ` ⚠ N`
    //（Warning 角色，与状态栏 steering 徽标同族）。
    if dsh.unknown_events > 0 {
        prefix.push(Span::styled(
            format!(" ⚠ {}", dsh.unknown_events),
            theme::style(theme::Role::Warning),
        ));
    }
    prefix
}

fn permission_dialog_title(queue_total: usize, locale: LocaleContext) -> String {
    let base = locale.text("tui.permission");
    if queue_total > 1 {
        let badge = locale.render(
            &UiMessage::new("tui.permission_queue")
                .arg("current", "1")
                .arg("total", queue_total.to_string()),
        );
        format!("{base} · {badge}")
    } else {
        base.to_owned()
    }
}

/// 底部 Inline Dock 紧凑头部：边框已标明 `Permission`，省去重复标题与空行，
/// 把更多纵向空间留给参数/Diff 审阅区。
fn permission_dock_headers(
    request: &PermissionRequest,
    locale: LocaleContext,
) -> Vec<Line<'static>> {
    let tool = locale.render(&clat_core::client_ports::presentation::tool_action(
        &request.tool,
    ));
    let effect = locale.render(&clat_core::client_ports::presentation::tool_effect(
        request.effect,
    ));
    let mut lines = vec![Line::from(vec![
        Span::styled(tool, theme::style(theme::Role::Bold)),
        Span::styled(format!("  ·  {effect}"), theme::style(theme::Role::Dim)),
    ])];
    if !request.reason.trim().is_empty() {
        lines.push(Line::from(Span::styled(
            request.reason.clone(),
            theme::style(theme::Role::Dim),
        )));
    }
    lines
}

fn permission_argument_lines(
    request: &PermissionRequest,
    argument_width: usize,
    locale: LocaleContext,
) -> Vec<Line<'static>> {
    match tool_argument_lines_localized(&request.tool, &request.arguments, argument_width, locale) {
        Some(preview) => preview,
        None => {
            let pretty = serde_json::to_string_pretty(&request.arguments)
                .unwrap_or_else(|_| "<unavailable>".into());
            let mut json_lines = Vec::new();
            for source_line in pretty.split('\n') {
                for wrapped in wrap_text(source_line, argument_width) {
                    json_lines.push(Line::from(format!("  {wrapped}")));
                }
            }
            json_lines
        }
    }
}

fn permission_escalation_hint(escalations: &[PermissionMode], locale: LocaleContext) -> String {
    escalations
        .iter()
        .map(|mode| match mode {
            PermissionMode::ProjectWrite => locale.text("tui.permission_escalate_scope_write"),
            PermissionMode::FullAccess => locale.text("tui.permission_escalate_scope_full"),
            PermissionMode::ReadOnly => "",
        })
        .filter(|hint| !hint.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

fn render_compact_permission_warning(
    frame: &mut Frame,
    area: Rect,
    dock_area: Rect,
    docked: bool,
    title: &str,
    locale: LocaleContext,
) {
    let compact = vec![
        Line::from(Span::styled(
            locale.text("tui.permission_required"),
            theme::style(theme::Role::Bold),
        )),
        Line::from(locale.text("tui.terminal_is_too_small_to_review_arguments")),
        Line::from(locale.text("tui.maximize_to_continue_esc_n_deny")),
    ];
    let dialog = if docked {
        dock_area
    } else {
        let max_h = popup_height_cap(area).min(area.height.saturating_sub(2));
        centered_rect(84, modal_outer_height(compact.len() as u16, max_h), area)
    };
    if !docked {
        clear_popup_with_guards(frame, dialog);
    } else {
        frame.render_widget(Clear, dialog);
    }
    frame.render_widget(Paragraph::new(compact).block(popup_block(title)), dialog);
}

fn append_permission_footer(
    lines: &mut Vec<Line<'static>>,
    pending: &PendingPermission,
    start: usize,
    end: usize,
    escalation_hint: &str,
    argument_width: usize,
    locale: LocaleContext,
) {
    let mode_hint = if pending.fullscreen {
        locale.text("tui.permission_dock_hint")
    } else {
        locale.text("tui.permission_fullscreen_hint")
    };
    let progress = locale.render(
        &UiMessage::new("tui.message_arguments_lines_value_value_of_value_pgup_pgdn_home_end")
            .arg(
                "value1",
                (start.saturating_add(1).min(pending.argument_line_count)).to_string(),
            )
            .arg("value2", end.to_string())
            .arg("value3", pending.argument_line_count.to_string()),
    );
    let hint = format!("{progress} · {mode_hint}");
    let style = theme::style(theme::Role::Bold);
    let width = permission_hint_width(argument_width);
    for row in wrap_keeping_phrases(&hint, width) {
        lines.push(Line::from(Span::styled(row, style)));
    }
    lines.push(Line::from(""));
    if let Some(buffer) = &pending.reject_input {
        lines.push(Line::from(Span::styled(
            locale.text("tui.permission_reject_reason_prompt"),
            theme::style(theme::Role::Warning),
        )));
        lines.extend(ask_custom_input_lines(buffer, argument_width));
        return;
    }
    let mut actions = if pending.reviewed_to_end {
        locale.text("tui.enter_y_allow_esc_n_deny").to_owned()
    } else {
        locale
            .text("tui.review_through_the_final_line_to_enable_allow_esc_n_deny")
            .to_owned()
    };
    if pending.allow_reject_reason {
        let reject_hint = locale.text("tui.permission_reject_reason_hint");
        actions = format!("{actions} · {reject_hint}");
    }
    if pending.reviewed_to_end && !escalation_hint.is_empty() {
        actions = format!("{actions}\n{escalation_hint}");
    }
    let width = permission_hint_width(argument_width);
    for action in actions.split('\n') {
        for row in wrap_keeping_phrases(action, width) {
            lines.push(Line::from(Span::styled(
                row,
                theme::style(theme::Role::Bold),
            )));
        }
    }
}

fn build_ask_body_lines(
    pending: &PendingAskUser,
    inner_width: usize,
    locale: LocaleContext,
) -> (Vec<Line<'static>>, Option<(usize, usize)>) {
    let mut lines: Vec<Line<'static>> = Vec::new();
    for wrapped in wrap_text(&pending.question.question_text(locale), inner_width) {
        lines.push(Line::from(wrapped));
    }
    lines.push(Line::from(""));
    let focus_range = if let Some(buffer) = &pending.custom {
        let start = lines.len();
        lines.extend(ask_custom_input_lines(buffer, inner_width));
        Some((start, lines.len()))
    } else {
        let base = lines.len();
        let (opt_lines, opt_range) = ask::option_lines_with_selection_range(
            &pending.question,
            pending.selection,
            inner_width,
            locale,
        );
        lines.extend(opt_lines);
        let mut focus = opt_range.map(|(s, e)| (base + s, base + e));
        if pending.question.allow_custom {
            let custom_start = lines.len();
            let selected = pending.selection == pending.question.options.len();
            lines.push(custom_question_option(selected, locale, inner_width));
            if selected {
                focus = Some((custom_start, lines.len()));
            }
        }
        focus
    };
    (lines, focus_range)
}

fn keep_range_in_view(scroll: usize, visible: usize, start: usize, end: usize) -> usize {
    if start < scroll {
        start
    } else if end > scroll + visible {
        let height = end.saturating_sub(start);
        if height >= visible {
            start
        } else {
            end.saturating_sub(visible)
        }
    } else {
        scroll
    }
}

/// 扣除顶部 Sticky 占用的行，返回允许绘制块边框、按钮与热区的可见窗口。
fn visible_chrome_window(content: Rect, start: usize, pinned: u16) -> Option<(Rect, usize)> {
    let height = content.height.saturating_sub(pinned);
    (height > 0).then(|| {
        (
            Rect {
                y: content.y.saturating_add(pinned),
                height,
                ..content
            },
            start.saturating_add(usize::from(pinned)),
        )
    })
}

#[cfg(test)]
mod chrome_sticky_tests {
    use super::*;
    use crate::tui::scrollback::{BlockSpan, clip_block};

    #[test]
    fn sticky_header_crops_covered_block_top_and_hides_completely_covered_block() {
        let content = Rect::new(2, 1, 60, 12);
        let (visible, visible_start) = visible_chrome_window(content, 10, 2).unwrap();
        assert_eq!(visible, Rect::new(2, 3, 60, 10));
        assert_eq!(visible_start, 12);

        // 首行落入 Sticky 区域（10..16）应标记 crop_top=true，从而隐藏并注销按钮热区。
        let partial = BlockSpan {
            index: 0,
            count: 1,
            key: 2,
            start: 10,
            end: 16,
        };
        let clipped = clip_block(&partial, visible, visible_start).unwrap();
        assert!(clipped.crop_top);
        assert_eq!(clipped.rect.y, 3);
        assert_eq!(clipped.rect.height, 4);

        // 完全被 Sticky 遮挡的块（10..12）应直接不可见。
        let hidden = BlockSpan {
            index: 1,
            count: 1,
            key: 4,
            start: 10,
            end: 12,
        };
        assert!(clip_block(&hidden, visible, visible_start).is_none());

        // 紧邻 Sticky 下方的块（12..16）不应被裁顶，按钮正常显示在 y=3。
        let below = BlockSpan {
            index: 2,
            count: 1,
            key: 6,
            start: 12,
            end: 16,
        };
        let shown = clip_block(&below, visible, visible_start).unwrap();
        assert!(!shown.crop_top);
        assert_eq!(shown.rect.y, 3);
    }
}
