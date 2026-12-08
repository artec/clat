//! `/resume` 会话选择器：二级面板，与 /model 选择器同款交互
//! （↑/↓/j/k 导航、Enter 确认、1-9 快选、Esc 取消、鼠标点击）。
//!
//! 会话列表按最近活动在前；会话是懒物化的——从未落盘的空会话不在
//! 列表里出现，列表里出现的都是可恢复的实质会话。
//!
//! dsh 数据形态（D-2 §2.5，2026-08-23 负责人返工后终版）：**单一分组
//! 列表**——全部工作区常显，每组一条「分组头行」（工作区名，不可
//! 选、Faint 样式、上下键自动跳过），行内不再带工作区标签；打开时
//! 光标定位到当前工作区组（活跃会话所属；无活跃会话→最近活跃组）。
//! local 形态字节级不变（dsh 分支只在 `dsh = Some` 时激活）。

use super::popup::{
    DialogSections, DialogSize, dialog_sections, paint_dialog, selected_window_start,
};
use crate::SessionSummary;
use crate::dsh::files::DshSessionRow;
use crate::session::id::SessionId;
use clat_core::client_ports::presentation::UiMessage;
use crossterm::event::{KeyCode, KeyEvent, MouseButton, MouseEvent, MouseEventKind};
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use unicode_width::UnicodeWidthStr;

mod search;

#[derive(Debug)]
pub(crate) enum ResumeAction {
    Continue,
    /// 用户确认恢复某个会话。
    Open(SessionId),
    Organize {
        id: SessionId,
        pinned: Option<bool>,
        archived: Option<bool>,
    },
    StopAndArchive {
        id: SessionId,
    },
    /// SL-U3：删除某个已归档会话（两次 D 确认后；core 侧守卫兜底）。
    Delete {
        id: SessionId,
    },
    /// dsh 形态：恢复某个宿主会话（携带收养所需的 workspace_path）。
    OpenDsh(Box<DshResumeRow>),
    SearchDsh {
        request: uuid::Uuid,
        query: String,
    },
    OrganizeDsh {
        id: String,
        operation: crate::dsh::workspace::Operation,
    },
    Cancel,
}

/// dsh 选择器的行数据（`DshSessionRow` 的 UI 适配拷贝——files.rs 协议
/// 层零改动，INV-U4）。
#[derive(Clone, Debug)]
pub(crate) struct DshResumeRow {
    pub(crate) session_id: String,
    pub(crate) workspace_title: String,
    pub(crate) workspace_path: String,
    pub(crate) title: Option<String>,
    pub(crate) activity_ms: i64,
    pub(crate) migration_required: bool,
}

impl DshResumeRow {
    pub(super) fn from_source(row: &DshSessionRow) -> Self {
        Self {
            session_id: row.session_id.clone(),
            workspace_title: row.workspace_title.clone(),
            workspace_path: row.workspace_path.clone(),
            title: row.title.clone(),
            activity_ms: row.activity_ms,
            migration_required: row.migration_required,
        }
    }

    /// 行标题：会话标题或 id 尾 8 字符（无标题会话的稳定可读形式）。
    fn display_title(&self) -> String {
        self.title.clone().unwrap_or_else(|| {
            format!(
                "…{}",
                self.session_id
                    .chars()
                    .rev()
                    .take(8)
                    .collect::<Vec<_>>()
                    .into_iter()
                    .rev()
                    .collect::<String>()
            )
        })
    }
}

/// dsh 扁平行模型：分组头（工作区名，不可选）+ 会话行（引用
/// `all_rows` 下标）。分组按首次出现排序 = 最近活跃的工作区组在前
///（`files::read_sessions` 已按活跃时间降序）。
#[derive(Clone, Debug)]
enum DshPickerRow {
    Group(String),
    Session(usize),
}

pub(crate) struct DshResumeData {
    all_rows: Vec<DshResumeRow>,
    rows: Vec<DshPickerRow>,
    current_session: Option<String>,
    workspace: Option<crate::dsh::workspace::State>,
    list_request: Option<uuid::Uuid>,
    search: Option<search::State>,
}

impl DshResumeData {
    fn archived(&self, session: &str) -> bool {
        self.workspace.as_ref().is_some_and(|workspace| {
            workspace
                .archived_session_ids
                .iter()
                .any(|id| id == session)
        })
    }

    fn pin_rank(&self, session: &str) -> usize {
        self.workspace
            .as_ref()
            .and_then(|workspace| {
                workspace
                    .pinned_session_ids
                    .iter()
                    .position(|id| id == session)
            })
            .unwrap_or(usize::MAX)
    }
    /// 会话行的行号序列（快选编号与数字键的映射基准）。
    fn session_positions(&self) -> Vec<usize> {
        self.rows
            .iter()
            .enumerate()
            .filter_map(|(index, row)| matches!(row, DshPickerRow::Session(_)).then_some(index))
            .collect()
    }

    fn session_at(&self, position: usize) -> Option<&DshResumeRow> {
        match self.rows.get(position) {
            Some(DshPickerRow::Session(index)) => self.all_rows.get(*index),
            _ => None,
        }
    }

    fn first_in_current_workspace(&self) -> Option<usize> {
        let current = self.current_session.as_deref()?;
        let workspace = &self
            .all_rows
            .iter()
            .find(|row| row.session_id == current)?
            .workspace_path;
        self.rows.iter().enumerate().find_map(|(position, _)| {
            self.session_at(position)
                .is_some_and(|row| row.workspace_path == *workspace)
                .then_some(position)
        })
    }
}

pub(crate) struct SessionPicker {
    pub(crate) locale: clat_core::client_ports::presentation::LocaleContext,
    all_sessions: Vec<SessionSummary>,
    filter: String,
    filtering: bool,
    sessions: Vec<SessionSummary>,
    selected: usize,
    /// 当前会话 id，列表中标记 current。
    current: Option<SessionId>,
    /// dsh 数据形态（Some 时行为/渲染切 dsh 分支，local 字段不读）。
    dsh: Option<Box<DshResumeData>>,
    show_archived: bool,
    archive_confirmation: Option<SessionId>,
    /// SL-U3：两次 D 删除的布防目标（仅归档列表）。
    delete_confirmation: Option<SessionId>,
    share_only: bool,
}

impl SessionPicker {
    pub(super) fn paste_filter(&mut self, text: &str) {
        if self.dsh_list_request().is_some() {
            return;
        }
        self.filtering = true;
        self.filter.extend(
            text.chars()
                .filter(|c| !c.is_control())
                .take(256usize.saturating_sub(self.filter.chars().count())),
        );
        self.apply_filter();
    }

    fn handle_filter_key(&mut self, key: KeyEvent) -> bool {
        if !self.filtering {
            if key.code == KeyCode::Char('/') {
                self.filtering = true;
                return true;
            }
            if key.code == KeyCode::Esc && !self.filter.is_empty() {
                self.filter.clear();
                self.apply_filter();
                return true;
            }
            return false;
        }
        match key.code {
            KeyCode::Esc => {
                self.filtering = false;
                self.filter.clear();
            }
            KeyCode::Enter => {
                self.filtering = false;
            }
            KeyCode::Backspace => {
                self.filter.pop();
            }
            KeyCode::Char(ch)
                if !key.modifiers.intersects(
                    crossterm::event::KeyModifiers::CONTROL | crossterm::event::KeyModifiers::ALT,
                ) =>
            {
                if self.filter.chars().count() < 256 {
                    self.filter.push(ch);
                }
            }
            _ => {}
        }
        self.apply_filter();
        true
    }

    fn apply_filter(&mut self) {
        if let Some(dsh) = self.dsh.as_mut() {
            dsh.search = None;
        }
        let query = self.filter.to_lowercase();
        self.sessions = self
            .all_sessions
            .iter()
            .filter(|session| {
                if session.archived != self.show_archived
                    && Some(&session.id) != self.current.as_ref()
                {
                    return false;
                }
                super::command_palette::fuzzy_score(
                    &format!("{} {}", session.title.as_deref().unwrap_or(""), session.id),
                    &query,
                )
                .is_some()
            })
            .cloned()
            .collect();
        self.selected = 0;
        if let Some(dsh) = self.dsh.as_mut() {
            dsh.rows.clear();
            let mut groups = Vec::new();
            for row in &dsh.all_rows {
                if !groups.contains(&row.workspace_path) {
                    groups.push(row.workspace_path.clone());
                }
            }
            for path in groups {
                let mut indices: Vec<_> = dsh
                    .all_rows
                    .iter()
                    .enumerate()
                    .filter(|(_, row)| {
                        row.workspace_path == path
                            && dsh.archived(&row.session_id) == self.show_archived
                            && super::command_palette::fuzzy_score(
                                &format!("{} {}", row.display_title(), row.session_id),
                                &query,
                            )
                            .is_some()
                    })
                    .map(|(i, _)| i)
                    .collect();
                indices.sort_by_key(|index| dsh.pin_rank(&dsh.all_rows[*index].session_id));
                if let Some(first) = indices.first() {
                    dsh.rows.push(DshPickerRow::Group(
                        dsh.all_rows[*first].workspace_title.clone(),
                    ));
                    dsh.rows
                        .extend(indices.into_iter().map(DshPickerRow::Session));
                }
            }
            self.selected = dsh.session_positions().first().copied().unwrap_or(0);
        }
    }

    pub fn new(sessions: Vec<SessionSummary>, current: Option<SessionId>) -> Self {
        let mut picker = Self {
            locale: clat_core::client_ports::presentation::LocaleContext::default(),
            all_sessions: sessions.clone(),
            filter: String::new(),
            filtering: false,
            sessions,
            selected: 0,
            current,
            dsh: None,
            show_archived: false,
            archive_confirmation: None,
            delete_confirmation: None,
            share_only: false,
        };
        picker.apply_filter();
        picker
    }

    pub(in crate::tui) fn new_share(sessions: Vec<SessionSummary>) -> Self {
        let mut picker = Self::new(sessions, None);
        picker.share_only = true;
        picker
    }

    pub(in crate::tui) fn replace_sessions(&mut self, sessions: Vec<SessionSummary>) {
        let selected = self.sessions.get(self.selected).map(|s| s.id.clone());
        self.all_sessions = sessions;
        self.archive_confirmation = None;
        self.delete_confirmation = None;
        self.apply_filter();
        if let Some(selected) = selected {
            self.selected = self
                .sessions
                .iter()
                .position(|s| s.id == selected)
                .unwrap_or(0);
        }
    }

    /// SL-U2（INV-SL3）：归档当前会话跳转新会话后，原会话不再是当前
    /// 会话——清除 ✓/过滤豁免所依据的 current。
    pub(in crate::tui) fn clear_current(&mut self) {
        self.current = None;
    }

    /// dsh 形态构造：全部工作区常显（分组头 + 会话行）；光标定位到
    /// 当前工作区组的首个会话行——活跃会话所属组；无活跃会话或无
    /// 匹配 → 最近活跃组（活跃降序首行所属组）。
    pub fn new_dsh(rows: Vec<DshSessionRow>, current_session: Option<String>) -> Self {
        let all_rows: Vec<DshResumeRow> = rows.iter().map(DshResumeRow::from_source).collect();
        // 分组：按 workspace_path 首次出现（all_rows 已按活跃降序）。
        let mut group_order: Vec<String> = Vec::new();
        for row in &all_rows {
            if !group_order.contains(&row.workspace_path) {
                group_order.push(row.workspace_path.clone());
            }
        }
        let mut flat = Vec::new();
        let mut first_session_row: Option<usize> = None;
        for path in &group_order {
            let header = all_rows
                .iter()
                .find(|row| &row.workspace_path == path)
                .map(|row| row.workspace_title.clone())
                .unwrap_or_default();
            flat.push(DshPickerRow::Group(header));
            for (index, row) in all_rows.iter().enumerate() {
                if row.workspace_path == *path {
                    if first_session_row.is_none() {
                        first_session_row = Some(flat.len());
                    }
                    flat.push(DshPickerRow::Session(index));
                }
            }
        }
        let dsh = DshResumeData {
            all_rows,
            rows: flat,
            current_session,
            workspace: None,
            list_request: None,
            search: None,
        };
        let selected = dsh
            .first_in_current_workspace()
            .or(first_session_row)
            .unwrap_or(0);
        Self {
            locale: clat_core::client_ports::presentation::LocaleContext::default(),
            all_sessions: Vec::new(),
            filter: String::new(),
            filtering: false,
            sessions: Vec::new(),
            selected,
            current: None,
            show_archived: false,
            archive_confirmation: None,
            delete_confirmation: None,
            share_only: false,
            dsh: Some(Box::new(dsh)),
        }
    }

    pub(super) fn loading_dsh(current: Option<String>, request: uuid::Uuid) -> Self {
        let mut picker = Self::new_dsh(Vec::new(), current);
        picker.dsh.as_mut().expect("DSH picker").list_request = Some(request);
        picker
    }

    pub(super) fn dsh_list_request(&self) -> Option<uuid::Uuid> {
        self.dsh.as_ref()?.list_request
    }

    pub fn row_count(&self) -> usize {
        match self.dsh.as_deref() {
            Some(dsh) => dsh.rows.len(),
            None => self.sessions.len(),
        }
    }

    pub(super) fn dsh_workspace(&mut self, state: Option<&crate::dsh::workspace::State>) {
        let Some(dsh) = self.dsh.as_mut() else { return };
        if dsh.workspace.as_ref() == state {
            return;
        }
        let selected = dsh
            .session_at(self.selected)
            .map(|row| row.session_id.clone());
        dsh.workspace = state.cloned();
        self.apply_filter();
        if let Some(dsh) = &self.dsh {
            let position = selected.and_then(|selected| {
                dsh.session_positions().into_iter().find(|position| {
                    dsh.session_at(*position)
                        .is_some_and(|row| row.session_id == selected)
                })
            });
            self.selected = position
                .or_else(|| dsh.first_in_current_workspace())
                .unwrap_or(self.selected);
            if self.archive_confirmation.as_ref().is_some_and(|id| {
                dsh.archived(id.as_str())
                    || dsh
                        .session_at(self.selected)
                        .is_none_or(|row| row.session_id != id.as_str())
            }) {
                self.archive_confirmation = None;
            }
        }
    }

    fn header_rows(&self) -> usize {
        usize::from(self.filtering || !self.filter.is_empty())
    }

    pub(super) fn dialog_layout(&self, area: Rect) -> DialogSections {
        DialogSize::List.layout(area, self.header_rows(), self.row_count().max(1), 1)
    }

    pub(super) fn shortcut_hints(&self) -> Vec<super::shortcuts_bar::Hint> {
        use super::shortcuts_bar::{hint, hints};
        if self.filtering {
            return hints(&[
                ("Enter", "tui.shortcuts_keep_filter"),
                ("Esc", "tui.shortcuts_clear_filter"),
            ]);
        }
        let escape = if self.filter.is_empty() {
            "tui.shortcuts_close"
        } else {
            "tui.shortcuts_clear_filter"
        };
        let mut items = hints(&[("/", "tui.shortcuts_query"), ("Esc", escape)]);
        if self.row_count() > 0 {
            items.splice(
                0..0,
                hints(&[
                    ("Enter", "tui.shortcuts_open"),
                    ("↑/↓", "tui.shortcuts_select"),
                ]),
            );
        }
        if let Some(dsh) = self.dsh.as_ref() {
            if dsh.workspace.is_some() {
                items.push(hint("F2", "tui.shortcuts_archived"));
                if let Some(row) = dsh.session_at(self.selected) {
                    if dsh.archived(&row.session_id) {
                        items.push(hint("a", "tui.shortcuts_restore"));
                    } else {
                        let pin = if dsh.pin_rank(&row.session_id) == usize::MAX {
                            "tui.shortcuts_pin"
                        } else {
                            "tui.shortcuts_unpin"
                        };
                        items.push(hint("p", pin));
                        items.push(hint("a", "tui.shortcuts_archive"));
                    }
                }
            }
        } else {
            items.push(hint("F2", "tui.shortcuts_archived"));
            if !self.share_only
                && let Some(session) = self.sessions.get(self.selected)
            {
                if session.archived {
                    items.push(hint("a", "tui.shortcuts_restore"));
                    let label = if self.delete_confirmation.as_ref() == Some(&session.id) {
                        "tui.shortcuts_confirm_delete"
                    } else {
                        "tui.shortcuts_delete"
                    };
                    items.insert(0, hint("d", label));
                } else {
                    items.push(hint(
                        "p",
                        if session.pinned {
                            "tui.shortcuts_unpin"
                        } else {
                            "tui.shortcuts_pin"
                        },
                    ));
                    items.push(hint("a", "tui.shortcuts_archive"));
                }
            }
        }
        items
    }

    pub fn handle_key(&mut self, key: KeyEvent) -> ResumeAction {
        if !matches!(key.code, KeyCode::Char('a' | 'A'))
            && self.archive_confirmation.take().is_some()
            && key.code == KeyCode::Esc
        {
            return ResumeAction::Continue;
        }
        if self.dsh_list_request().is_some() {
            return if key.code == KeyCode::Esc {
                ResumeAction::Cancel
            } else {
                ResumeAction::Continue
            };
        }
        if let Some(action) = self.handle_dsh_search_key(key) {
            return action;
        }
        if self.handle_filter_key(key) {
            return ResumeAction::Continue;
        }
        if let Some(data) = self.dsh.take() {
            let mut data = data;
            if key.code == KeyCode::F(2) && data.workspace.is_some() {
                self.dsh = Some(data);
                self.show_archived = !self.show_archived;
                self.archive_confirmation = None;
                self.apply_filter();
                return ResumeAction::Continue;
            }
            let action = self.handle_key_dsh(&mut data, key);
            self.dsh = Some(data);
            return action;
        }
        if let Some(action) = self.organization_key(key) {
            return action;
        }
        if self.sessions.is_empty() {
            return match key.code {
                KeyCode::Esc => ResumeAction::Cancel,
                KeyCode::Enter if self.filter.is_empty() => ResumeAction::Cancel,
                _ => ResumeAction::Continue,
            };
        }
        match key.code {
            KeyCode::Esc => ResumeAction::Cancel,
            KeyCode::Up | KeyCode::Char('k') => {
                self.selected = (self.selected + self.row_count() - 1) % self.row_count();
                ResumeAction::Continue
            }
            KeyCode::Down | KeyCode::Char('j') => {
                self.selected = (self.selected + 1) % self.row_count();
                ResumeAction::Continue
            }
            KeyCode::Enter => ResumeAction::Open(self.sessions[self.selected].id.clone()),
            KeyCode::Char(ch) if ch.is_ascii_digit() && ch != '0' => {
                let index = (ch as usize - '1' as usize).min(8);
                match self.sessions.get(index) {
                    Some(session) => ResumeAction::Open(session.id.clone()),
                    None => ResumeAction::Continue,
                }
            }
            _ => ResumeAction::Continue,
        }
    }

    /// dsh 键位：与 local 逐键一致；上下键在会话行之间移动（分组头
    /// 不可选，自动跳过）。
    fn handle_key_dsh(&mut self, dsh: &mut DshResumeData, key: KeyEvent) -> ResumeAction {
        if let Some(action) = self.dsh_organization_key(dsh, key.code) {
            return action;
        }
        let positions = dsh.session_positions();
        if positions.is_empty() {
            return match key.code {
                KeyCode::Esc => ResumeAction::Cancel,
                KeyCode::Enter if self.filter.is_empty() => ResumeAction::Cancel,
                _ => ResumeAction::Continue,
            };
        }
        let ordinal = positions
            .iter()
            .position(|position| *position == self.selected)
            .unwrap_or(0);
        match key.code {
            KeyCode::Esc => ResumeAction::Cancel,
            KeyCode::Up | KeyCode::Char('k') => {
                let previous = (ordinal + positions.len() - 1) % positions.len();
                self.selected = positions[previous];
                ResumeAction::Continue
            }
            KeyCode::Down | KeyCode::Char('j') => {
                let next = (ordinal + 1) % positions.len();
                self.selected = positions[next];
                ResumeAction::Continue
            }
            KeyCode::Enter => match dsh.session_at(self.selected) {
                Some(row) if !dsh.archived(&row.session_id) => {
                    ResumeAction::OpenDsh(Box::new(row.clone()))
                }
                _ => ResumeAction::Continue,
            },
            KeyCode::Char(ch) if ch.is_ascii_digit() && ch != '0' => {
                let ordinal = (ch as usize - '1' as usize).min(8);
                match positions
                    .get(ordinal)
                    .and_then(|position| dsh.session_at(*position))
                {
                    Some(row) if !dsh.archived(&row.session_id) => {
                        ResumeAction::OpenDsh(Box::new(row.clone()))
                    }
                    _ => ResumeAction::Continue,
                }
            }
            _ => ResumeAction::Continue,
        }
    }

    fn dsh_organization_key(&mut self, dsh: &DshResumeData, key: KeyCode) -> Option<ResumeAction> {
        use crate::dsh::workspace::Operation;
        let confirmation = self.archive_confirmation.take();
        dsh.workspace.as_ref()?;
        let row = dsh.session_at(self.selected)?;
        let archived = dsh.archived(&row.session_id);
        let id = SessionId::new(&row.session_id);
        let operation = match key {
            KeyCode::Char('p' | 'P') if !archived => {
                if dsh.pin_rank(&row.session_id) == usize::MAX {
                    Operation::Pin
                } else {
                    Operation::Unpin
                }
            }
            KeyCode::Char('a' | 'A') if archived => Operation::Restore,
            KeyCode::Char('a' | 'A') if confirmation.as_ref() == Some(&id) => {
                Operation::StopAndArchive
            }
            KeyCode::Char('a' | 'A') => Operation::Archive,
            _ => return None,
        };
        Some(ResumeAction::OrganizeDsh {
            id: row.session_id.clone(),
            operation,
        })
    }

    pub(in crate::tui) fn confirm_stop_and_archive(&mut self, id: &str) -> bool {
        let selected = match self.dsh.as_ref() {
            Some(dsh) => {
                !dsh.archived(id)
                    && dsh
                        .session_at(self.selected)
                        .is_some_and(|row| row.session_id == id)
            }
            None => {
                !self.share_only
                    && self
                        .sessions
                        .get(self.selected)
                        .is_some_and(|row| !row.archived && row.id.as_str() == id)
            }
        };
        if selected {
            self.archive_confirmation = Some(SessionId::new(id));
        }
        selected
    }

    pub fn handle_mouse(&mut self, mouse: MouseEvent, area: Rect) -> ResumeAction {
        if mouse.kind != MouseEventKind::Down(MouseButton::Left) || self.row_count() == 0 {
            return ResumeAction::Continue;
        }
        if !area.contains((mouse.column, mouse.row).into()) {
            return ResumeAction::Continue;
        }
        let first =
            selected_window_start(self.selected, self.row_count(), usize::from(area.height));
        let row = first + usize::from(mouse.row - area.y);
        match self.dsh.as_deref() {
            Some(dsh) => match dsh.session_at(row) {
                Some(row_data) if !dsh.archived(&row_data.session_id) => {
                    ResumeAction::OpenDsh(Box::new(row_data.clone()))
                }
                _ => ResumeAction::Continue,
            },
            None => match self.sessions.get(row) {
                Some(session) => ResumeAction::Open(session.id.clone()),
                None => ResumeAction::Continue,
            },
        }
    }

    pub fn draw(&self, frame: &mut Frame, area: Rect, layout: &super::render::chrome::LayoutRects) {
        let title = if self.share_only {
            self.locale.text("input.share_session")
        } else if self.show_archived {
            self.locale.text("tui.resume_archived")
        } else {
            "/resume"
        };
        let parts = dialog_sections(area, self.header_rows(), self.row_count().max(1), 1);
        paint_dialog(frame, area, title, false);
        if !parts.head.is_empty() {
            let filter = self.locale.render(
                &UiMessage::new(if self.dsh.is_some() {
                    "tui.dsh_session_search_input"
                } else {
                    "tui.message_filter_title_id_value_enter_browse_esc_clear"
                })
                .arg("value1", self.filter.as_str()),
            );
            frame.render_widget(Paragraph::new(filter), parts.head);
        }
        let mut lines = Vec::new();
        let width = usize::from(parts.body.width);
        if let Some(dsh) = self.dsh.as_deref() {
            self.draw_dsh(dsh, &mut lines, width);
        } else {
            self.draw_local(&mut lines, width);
        }
        if let Some(footer) = lines.pop() {
            frame.render_widget(footer, parts.footer);
        }
        lines.pop(); // The shared layout supplies the separator.
        let visible = usize::from(parts.body.height);
        let first = selected_window_start(self.selected, self.row_count(), visible);
        let mut lines: Vec<_> = lines.into_iter().skip(first).take(visible).collect();
        super::popup::hover_selectable(&mut lines, parts.body, layout);
        frame.render_widget(Paragraph::new(lines), parts.body);
    }

    fn highlight_title(
        &self,
        rendered: &str,
        prefix: &str,
        title: &str,
        index: usize,
    ) -> Line<'static> {
        let rest = rendered.strip_prefix(prefix).unwrap_or("");
        let len = rest
            .chars()
            .zip(title.chars())
            .take_while(|(a, b)| a == b)
            .map(|(c, _)| c.len_utf8())
            .sum::<usize>();
        let (label, suffix) = rest.split_at(len);
        super::popup::selectable_label(
            rendered.strip_suffix(rest).unwrap_or(rendered),
            label,
            suffix,
            &self.filter,
            index == self.selected,
        )
    }
    fn draw_local(&self, lines: &mut Vec<Line<'static>>, row_width: usize) {
        if self.sessions.is_empty() {
            lines.push(Line::from(if self.filter.is_empty() {
                self.locale
                    .text("tui.no_previous_conversations_in_this_project")
            } else {
                self.locale.text("tui.no_matching_conversations_title_id")
            }));
            lines.push(Line::from(""));
            lines.push(Line::from(Span::styled(
                self.locale.text("tui.esc_close_527"),
                Style::default().add_modifier(Modifier::DIM),
            )));
        } else {
            let counts: Vec<_> = self
                .sessions
                .iter()
                .map(|session| {
                    self.locale.render(
                        &UiMessage::new("tui.session_messages").arg("count", session.message_count),
                    )
                })
                .collect();
            let count_width = counts.iter().map(|count| count.width()).max().unwrap_or(0);
            for (index, (session, count)) in self.sessions.iter().zip(&counts).enumerate() {
                let number = if index < 9 {
                    format!("{}", index + 1)
                } else {
                    " ".to_owned()
                };
                let title = session
                    .title
                    .as_deref()
                    .unwrap_or(self.locale.text("tui.untitled"));
                let pin = if session.pinned { "★ " } else { "" };
                let archive = if session.archived {
                    self.locale.text("tui.session_archived_suffix")
                } else {
                    ""
                };
                let current = Some(&session.id) == self.current.as_ref();
                // VP-3 四轮定稿：✓ 锚定名称——数字列之后、标题之前。
                let body = session_columns(
                    &format!("{pin}{title}{archive}"),
                    count,
                    count_width,
                    row_width,
                );
                let rendered = crate::tui::numbered_picker_row(
                    &number,
                    &body,
                    current,
                    row_width.saturating_sub(1),
                );
                let prefix = format!("{number} {} {pin}", if current { "✓" } else { " " });
                lines.push(self.highlight_title(&rendered, &prefix, title, index));
            }
            lines.push(Line::from(""));
            lines.push(Line::from(Span::styled(
                if self.share_only {
                    self.locale.text("input.share_picker_hint")
                } else if self.delete_confirmation.is_some() {
                    self.locale.text("tui.d_again_confirm_delete_esc_cancel")
                } else if self.archive_confirmation.is_some() {
                    self.locale.text("tui.dsh_confirm_stop_and_archive")
                } else if self.show_archived {
                    self.locale
                        .text("tui.enter_open_find_a_restore_f2_active_esc")
                } else {
                    self.locale
                        .text("tui.enter_open_find_p_pin_a_archive_f2_archived_esc")
                },
                Style::default().add_modifier(Modifier::DIM),
            )));
        }
    }

    /// dsh 行：分组头（Faint，不可选）+ 会话行
    /// 会话标题和活跃时间分别对齐，工作区归属由分组头表达，
    /// 行内不再带标签；✓ 锚定名称，居数字列之后（VP-3 四轮定稿）。
    fn draw_dsh(&self, dsh: &DshResumeData, lines: &mut Vec<Line<'static>>, row_width: usize) {
        if self.draw_dsh_search(dsh, lines, row_width) {
            return;
        }
        if dsh.rows.is_empty() {
            lines.push(Line::from(if dsh.list_request.is_some() {
                self.locale.text("tui.dsh_listing")
            } else if self.filter.is_empty() {
                self.locale.text("tui.no_dsh_sessions_new_to_start_one")
            } else {
                self.locale.text("tui.no_matching_conversations_title_id")
            }));
            lines.push(Line::from(""));
            lines.push(Line::from(Span::styled(
                self.locale.text("tui.esc_close_527"),
                Style::default().add_modifier(Modifier::DIM),
            )));
            return;
        }
        let mut session_ordinal = 0usize;
        for (index, row) in dsh.rows.iter().enumerate() {
            match row {
                DshPickerRow::Group(title) => {
                    lines.push(Line::from(Span::styled(
                        format!(" {title}"),
                        crate::tui::theme::style(crate::tui::theme::Role::Faint),
                    )));
                }
                DshPickerRow::Session(row_index) => {
                    let row = &dsh.all_rows[*row_index];
                    let number = if session_ordinal < 9 {
                        format!("{}", session_ordinal + 1)
                    } else {
                        " ".to_owned()
                    };
                    session_ordinal += 1;
                    let current = dsh.current_session.as_deref() == Some(row.session_id.as_str());
                    // VP-3 四轮定稿：✓ 锚定名称——数字列之后、标题之前。
                    let mut title = row.display_title();
                    if dsh.pin_rank(&row.session_id) != usize::MAX {
                        title.insert_str(0, "◆ ");
                    }
                    let activity = if row.migration_required {
                        self.locale
                            .text("tui.dsh_session_migration_required")
                            .to_owned()
                    } else {
                        format_activity(row.activity_ms)
                    };
                    let body = session_columns(&title, &activity, activity.width(), row_width);
                    let rendered = crate::tui::numbered_picker_row(
                        &number,
                        &body,
                        current,
                        row_width.saturating_sub(1),
                    );
                    let prefix = format!("{number} {} ", if current { "✓" } else { " " });
                    lines.push(self.highlight_title(&rendered, &prefix, &title, index));
                }
            }
        }
        lines.push(Line::from(""));
        let footer = if self.archive_confirmation.is_some() {
            "tui.dsh_confirm_stop_and_archive"
        } else if self.show_archived {
            "tui.dsh_archived_picker_hint"
        } else if dsh.workspace.is_some() {
            "tui.enter_open_find_p_pin_a_archive_f2_archived_esc"
        } else {
            "tui.select_enter_resume_1_9_quick_pick_filter_esc_close"
        };
        lines.push(Line::from(Span::styled(
            self.locale.text(footer),
            Style::default().add_modifier(Modifier::DIM),
        )));
    }
}

fn session_columns(title: &str, detail: &str, detail_width: usize, row_width: usize) -> String {
    // One navigation column, followed by the four columns for the number and current marker.
    let width = row_width.saturating_sub(5);
    let gap = 2;
    let title_width = width.saturating_sub(detail_width + gap);
    if title_width == 0 {
        return crate::tui::truncate_display_width(title, width);
    }
    let title = crate::tui::fit_display_width(title, title_width);
    let padding = " ".repeat(gap + detail_width.saturating_sub(detail.width()));
    format!("{title}{padding}{detail}")
}

impl SessionPicker {
    fn organization_key(&mut self, key: KeyEvent) -> Option<ResumeAction> {
        if key.code == KeyCode::F(2) {
            self.show_archived = !self.show_archived;
            self.archive_confirmation = None;
            self.delete_confirmation = None;
            self.apply_filter();
            return Some(ResumeAction::Continue);
        }
        if self.share_only {
            return None;
        }
        let session = self.sessions.get(self.selected)?;
        if !session.archived && matches!(key.code, KeyCode::Char('p' | 'P')) {
            self.archive_confirmation = None;
            self.delete_confirmation = None;
            return Some(ResumeAction::Organize {
                id: session.id.clone(),
                pinned: Some(!session.pinned),
                archived: None,
            });
        }
        if matches!(key.code, KeyCode::Char('a' | 'A')) {
            self.delete_confirmation = None;
            if self.archive_confirmation.take().as_ref() == Some(&session.id) && !session.archived {
                return Some(ResumeAction::StopAndArchive {
                    id: session.id.clone(),
                });
            }
            return Some(ResumeAction::Organize {
                id: session.id.clone(),
                pinned: None,
                archived: Some(!session.archived),
            });
        }
        // SL-U3：删除只布防于归档列表（F2）——活动域零删除入口，
        // core 侧 INV-SL1 兜底。两次 D 确认（profile_delete 先例）。
        if key.code == KeyCode::Char('d') || key.code == KeyCode::Char('D') {
            if self.show_archived && session.archived {
                self.archive_confirmation = None;
                if self.delete_confirmation.as_ref() == Some(&session.id) {
                    return Some(ResumeAction::Delete {
                        id: session.id.clone(),
                    });
                }
                self.delete_confirmation = Some(session.id.clone());
                return Some(ResumeAction::Continue);
            }
            self.archive_confirmation = None;
            self.delete_confirmation = None;
            return None;
        }
        self.archive_confirmation = None;
        self.delete_confirmation = None;
        None
    }
}

/// 活跃时间的稳定呈现：epoch ms → `MM-DD HH:MM`（UTC，纯函数——
/// 相对时间会随真实时钟漂移，快照需要确定性）。
pub(super) fn format_activity(epoch_ms: i64) -> String {
    let days = epoch_ms.div_euclid(86_400_000);
    let ms_of_day = epoch_ms.rem_euclid(86_400_000);
    let minutes = ms_of_day / 60_000;
    let (_, month, day) = civil_from_days(days);
    format!(
        "{month:02}-{day:02} {:02}:{:02}",
        (minutes / 60) % 24,
        minutes % 60
    )
}

pub(super) fn format_timestamp_utc(epoch_ms: i64) -> String {
    let days = epoch_ms.div_euclid(86_400_000);
    let minutes = epoch_ms.rem_euclid(86_400_000) / 60_000;
    let (year, month, day) = civil_from_days(days);
    format!(
        "{year:04}-{month:02}-{day:02} {:02}:{:02}",
        minutes / 60,
        minutes % 60
    )
}

/// Hinnant civil 算法（与 control_storage/timestamp.rs 同源；纯前端
/// 用途不值得跨模块暴露内核函数）。
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

#[cfg(test)]
mod tests {
    use super::*;
    use unicode_width::UnicodeWidthStr;

    #[test]
    fn session_picker_aligns_counts_with_mixed_and_long_titles() {
        use clat_core::client_ports::presentation::{Locale, LocaleContext};
        let sessions = [
            ("Rust", 7),
            ("中英 Agent 混排", 106),
            ("很长的会话标题 Rust 构建和项目排查记录 Tokyo Night", 1048),
        ]
        .into_iter()
        .map(|(title, message_count)| SessionSummary {
            id: SessionId::new(title),
            title: Some(title.into()),
            created_at_ms: 0,
            last_activity_ms: 0,
            message_count,
            turns: 1,
            pinned: message_count == 106,
            archived: false,
        })
        .collect();
        let mut picker = SessionPicker::new(sessions, None);
        for locale in [Locale::English, Locale::Simplified, Locale::Traditional] {
            picker.locale = LocaleContext::new(locale);
            let label = picker
                .locale
                .text("tui.session_messages")
                .split_once("{count}")
                .unwrap()
                .1;
            for width in [24, 80] {
                let mut lines = Vec::new();
                picker.draw_local(&mut lines, width);
                let columns: Vec<_> = lines[..picker.row_count()]
                    .iter()
                    .map(|line| {
                        let text = line.to_string();
                        let (before, _) = text.split_once(label).expect("message count fits");
                        assert!(line.width() <= width);
                        before.width()
                    })
                    .collect();
                assert_eq!(columns, [columns[0]; 3]);
            }
        }
    }

    #[test]
    fn session_filter_highlights_title_without_ordinal_or_message_count() {
        let mut picker = SessionPicker::new(
            vec![SessionSummary {
                id: SessionId::new("one"),
                title: Some("1 title".into()),
                created_at_ms: 0,
                last_activity_ms: 0,
                message_count: 1,
                turns: 1,
                pinned: false,
                archived: false,
            }],
            None,
        );
        picker.filter = "1".into();
        let mut lines = vec![];
        picker.draw_local(&mut lines, 80);
        let line = lines
            .iter()
            .find(|l| l.to_string().contains("1 title"))
            .unwrap();
        let hits: Vec<_> = line
            .spans
            .iter()
            .filter(|s| {
                s.style.fg == Some(crate::tui::theme::current().fuzzy_accent)
                    && s.style.add_modifier.contains(Modifier::BOLD)
            })
            .collect();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].content, "1");
        assert!(
            line.spans
                .iter()
                .take_while(|s| !std::ptr::eq(*s, hits[0]))
                .any(|s| s.content.contains('1'))
        );
    }

    /// SL-U3：删除只布防于归档列表——活动列表 D 不布防（清布防后落
    /// 普通）；归档列表两次 D 才删除；其余键/F2 取消布防。
    #[test]
    fn delete_arms_only_in_the_archived_list_and_requires_double_d() {
        let row = |id: &str, archived| SessionSummary {
            id: SessionId::new(id),
            title: Some(id.into()),
            created_at_ms: 0,
            last_activity_ms: 0,
            message_count: 2,
            turns: 1,
            pinned: false,
            archived,
        };
        let mut picker = SessionPicker::new(vec![row("active", false), row("old", true)], None);
        // 活动列表：D 不布防、不产生删除动作。
        assert!(matches!(
            picker.handle_key(KeyEvent::from(KeyCode::Char('d'))),
            ResumeAction::Continue
        ));
        assert!(picker.delete_confirmation.is_none());
        // 归档列表（F2）：首 D 布防、次 D 删除。
        picker.handle_key(KeyEvent::from(KeyCode::F(2)));
        assert_eq!(picker.sessions[0].id.as_str(), "old");
        assert!(matches!(
            picker.handle_key(KeyEvent::from(KeyCode::Char('d'))),
            ResumeAction::Continue
        ));
        assert_eq!(
            picker.delete_confirmation.as_ref().map(|id| id.as_str()),
            Some("old")
        );
        assert!(matches!(
            picker.handle_key(KeyEvent::from(KeyCode::Char('d'))),
            ResumeAction::Delete { id } if id.as_str() == "old"
        ));
        // 其余键取消布防；F2 切换清布防。
        picker.handle_key(KeyEvent::from(KeyCode::Char('d')));
        picker.handle_key(KeyEvent::from(KeyCode::Down));
        assert!(picker.delete_confirmation.is_none());
        picker.handle_key(KeyEvent::from(KeyCode::Char('d')));
        picker.handle_key(KeyEvent::from(KeyCode::F(2)));
        assert!(picker.delete_confirmation.is_none());
    }

    #[test]
    fn dsh_archive_requests_the_host_before_asking_to_stop_activity() {
        use crate::dsh::workspace::Operation;

        let mut picker = SessionPicker::new_dsh(fixture_rows(), None);
        picker.dsh_workspace(Some(&crate::dsh::workspace::State::default()));
        let archive = KeyCode::Char('a').into();
        let ResumeAction::OrganizeDsh {
            id,
            operation: Operation::Archive,
        } = picker.handle_key(archive)
        else {
            panic!("ordinary archive must ask the host without stopping");
        };
        assert!(!picker.confirm_stop_and_archive("unrelated-session"));
        assert!(picker.confirm_stop_and_archive(&id));
        assert!(matches!(
            picker.handle_key(KeyCode::Esc.into()),
            ResumeAction::Continue
        ));
        assert!(matches!(
            picker.handle_key(archive),
            ResumeAction::OrganizeDsh {
                operation: Operation::Archive,
                ..
            }
        ));
        assert!(picker.confirm_stop_and_archive(&id));
        assert!(
            matches!(picker.handle_key(archive), ResumeAction::OrganizeDsh {
            operation: Operation::StopAndArchive, id: target
        } if target == id)
        );
    }

    #[test]
    fn idle_archive_filter_precedence_and_restore_are_distinct() {
        let row = |id: &str, archived| SessionSummary {
            id: SessionId::new(id),
            title: Some(id.into()),
            created_at_ms: 0,
            last_activity_ms: 0,
            message_count: 2,
            turns: 1,
            pinned: false,
            archived,
        };
        let mut picker = SessionPicker::new(vec![row("active", false), row("old", true)], None);
        assert_eq!(picker.row_count(), 1);
        assert!(matches!(
            picker.handle_key(KeyEvent::from(KeyCode::Char('a'))),
            ResumeAction::Organize {
                archived: Some(true),
                ..
            }
        ));
        assert!(picker.confirm_stop_and_archive("active"));
        assert!(matches!(
            picker.handle_key(KeyCode::Esc.into()),
            ResumeAction::Continue
        ));
        assert!(picker.confirm_stop_and_archive("active"));
        assert!(matches!(
            picker.handle_key(KeyCode::Char('a').into()),
            ResumeAction::StopAndArchive { id } if id.as_str() == "active"
        ));
        picker.handle_key(KeyEvent::from(KeyCode::F(2)));
        assert_eq!(picker.sessions[0].id.as_str(), "old");
        assert!(matches!(
            picker.handle_key(KeyEvent::from(KeyCode::Char('a'))),
            ResumeAction::Organize {
                archived: Some(false),
                ..
            }
        ));
        picker.paste_filter("old");
        picker.replace_sessions(vec![row("active", false), row("old", true)]);
        assert!(picker.show_archived);
        assert_eq!(picker.filter, "old");
        assert_eq!(picker.sessions[0].id.as_str(), "old");
        picker.handle_key(KeyEvent::from(KeyCode::Esc));
        picker.handle_key(KeyEvent::from(KeyCode::Char('/')));
        assert!(matches!(
            picker.handle_key(KeyEvent::from(KeyCode::Char('p'))),
            ResumeAction::Continue
        ));
        assert_eq!(picker.filter, "p");
        assert!(picker.sessions.is_empty());
    }
    #[test]
    fn resume_filter_preserves_identity_and_is_recoverable_from_empty_results() {
        let sessions = [("id-one", "中文设计"), ("id-two", "Fix the parser")]
            .into_iter()
            .map(|(id, title)| SessionSummary {
                id: SessionId::new(id),
                title: Some(title.into()),
                created_at_ms: 0,
                last_activity_ms: 0,
                message_count: 2,
                turns: 1,
                pinned: false,
                archived: false,
            })
            .collect();
        let mut picker = SessionPicker::new(sessions, None);
        picker.paste_filter("中文");
        assert_eq!(picker.sessions.len(), 1);
        picker.handle_key(KeyEvent::from(KeyCode::Enter));
        assert!(
            matches!(picker.handle_key(KeyEvent::from(KeyCode::Enter)), ResumeAction::Open(id) if id.as_str() == "id-one")
        );
        picker.filter = "id-two".into();
        picker.apply_filter();
        assert_eq!(picker.sessions[0].id.as_str(), "id-two");
        picker.filter = "missing".into();
        picker.apply_filter();
        assert!(picker.sessions.is_empty());
        assert!(matches!(
            picker.handle_key(KeyEvent::from(KeyCode::Enter)),
            ResumeAction::Continue
        ));
        picker.handle_key(KeyEvent::from(KeyCode::Esc));
        assert_eq!(picker.sessions.len(), 2);
        let mut dsh = SessionPicker::new_dsh(fixture_rows(), None);
        dsh.paste_filter("adapter");
        assert_eq!(dsh.dsh.as_ref().unwrap().session_positions().len(), 1);
        dsh.handle_key(KeyEvent::from(KeyCode::Enter));
        assert!(
            matches!(dsh.handle_key(KeyEvent::from(KeyCode::Enter)), ResumeAction::OpenDsh(row) if row.session_id == "session-b1")
        );
    }

    #[test]
    fn dsh_content_search_rejects_stale_results_and_opens_the_host_match() {
        use crate::dsh::files::{SearchHit, SearchResults};
        let mut picker = SessionPicker::new_dsh(fixture_rows(), None);
        let answer = || SearchResults {
            items: vec![SearchHit {
                session_id: "session-b1".into(),
                snippet: "a literal phrase found only in the conversation".into(),
            }],
            has_more: false,
            sessions: Vec::new(),
        };
        picker.paste_filter("literal phrase");
        let ResumeAction::SearchDsh { request: stale, .. } =
            picker.handle_key(KeyEvent::from(KeyCode::F(3)))
        else {
            panic!("expect a host content search");
        };
        picker.handle_key(KeyEvent::from(KeyCode::Esc));
        picker.paste_filter("new query");
        let ResumeAction::SearchDsh { request, query } =
            picker.handle_key(KeyEvent::from(KeyCode::F(3)))
        else {
            panic!("expect a fresh search");
        };
        assert_eq!(query, "new query");
        picker.accept_dsh_search(stale, Ok(answer()));
        assert_eq!(picker.row_count(), 0);
        picker.accept_dsh_search(request, Ok(answer()));
        assert!(matches!(
            picker.handle_key(KeyEvent::from(KeyCode::Enter)),
            ResumeAction::OpenDsh(row) if row.session_id == "session-b1"
        ));
    }

    /// 活跃时间格式：固定 epoch 的稳定输出（快照确定性锚）。
    #[test]
    fn activity_format_is_stable_and_utc() {
        // 2026-08-23T14:05:00Z = 1787493900000 ms（整分）。
        assert_eq!(format_activity(1_787_493_900_000), "08-23 14:05");
        assert_eq!(format_activity(0), "01-01 00:00");
    }

    fn fixture_rows() -> Vec<DshSessionRow> {
        // 活跃降序：a1(5k) → b1(4k) → a2(3k)：alpha 组最近活跃在前，
        // 组内行 a1、a2 分列（分组不改变组间排序）。
        vec![
            DshSessionRow {
                session_id: "session-a1".into(),
                workspace_title: "alpha".into(),
                workspace_path: "/w/alpha".into(),
                title: Some("Fix the flaky test".into()),
                created_at_ms: 0,
                activity_ms: 5_000,
                migration_required: false,
            },
            DshSessionRow {
                session_id: "session-b1".into(),
                workspace_title: "beta".into(),
                workspace_path: "/w/beta".into(),
                title: Some("Port the adapter".into()),
                created_at_ms: 0,
                activity_ms: 4_000,
                migration_required: false,
            },
            DshSessionRow {
                session_id: "session-a2".into(),
                workspace_title: "alpha".into(),
                workspace_path: "/w/alpha".into(),
                title: None,
                created_at_ms: 0,
                activity_ms: 3_000,
                migration_required: false,
            },
        ]
    }

    /// 分组行模型（2026-08-23 返工终版）：常显全部分组、头行不可选
    /// （上下键跳过、数字键按会话序数）、打开定位当前工作区组、
    /// 无活跃会话→最近活跃组。
    #[test]
    fn grouped_rows_skip_headers_and_position_on_open() {
        // 有活跃会话（beta 组）→ 光标落在 beta 组首个会话行。
        let mut picker = SessionPicker::new_dsh(fixture_rows(), Some("session-b1".into()));
        match picker.handle_key(KeyEvent::from(KeyCode::Enter)) {
            ResumeAction::OpenDsh(row) => {
                assert_eq!(row.session_id, "session-b1");
                assert_eq!(row.workspace_path, "/w/beta");
            }
            other => panic!("opens positioned at the current workspace group: {other:?}"),
        }
        // 无活跃会话 → 最近活跃组（alpha）的首个会话行。
        let picker = SessionPicker::new_dsh(fixture_rows(), None);
        let positions = picker.dsh.as_ref().unwrap().session_positions();
        assert_eq!(
            picker.selected, positions[0],
            "no active session falls back to the most recently active group"
        );
        // 上下键跳过分组头：从首行向上绕到最末会话行（不是头行）。
        let mut picker = SessionPicker::new_dsh(fixture_rows(), None);
        picker.handle_key(KeyEvent::from(KeyCode::Up));
        let positions = picker.dsh.as_ref().unwrap().session_positions();
        assert_eq!(
            picker.selected,
            *positions.last().unwrap(),
            "Up wraps across headers onto the last session row"
        );
        // 全遍历：Down 一圈恰按序经过每个会话行（头行永不落）。
        let mut picker = SessionPicker::new_dsh(fixture_rows(), None);
        let positions = picker.dsh.as_ref().unwrap().session_positions();
        for expected in positions.iter() {
            assert_eq!(picker.selected, *expected);
            picker.handle_key(KeyEvent::from(KeyCode::Down));
        }
        // 数字键按显示序的会话序数（分组归并后：a1=1、a2=2、b1=3）。
        let mut picker = SessionPicker::new_dsh(fixture_rows(), None);
        match picker.handle_key(KeyEvent::from(KeyCode::Char('2'))) {
            ResumeAction::OpenDsh(row) => assert_eq!(row.session_id, "session-a2"),
            other => panic!("digit quick-pick counts sessions, not headers: {other:?}"),
        }
        let mut picker = SessionPicker::new_dsh(fixture_rows(), None);
        match picker.handle_key(KeyEvent::from(KeyCode::Char('3'))) {
            ResumeAction::OpenDsh(row) => assert_eq!(row.session_id, "session-b1"),
            other => panic!("digits cross group boundaries by display order: {other:?}"),
        }
    }

    #[test]
    fn dsh_resume_keeps_current_workspace_when_its_newest_row_is_archived() {
        let mut rows = fixture_rows();
        rows.push(DshSessionRow {
            session_id: "session-b2".into(),
            title: Some("Older session in the current workspace".into()),
            activity_ms: 2_000,
            ..rows[1].clone()
        });
        let mut picker = SessionPicker::new_dsh(rows, Some("session-b2".into()));
        picker.dsh_workspace(Some(&crate::dsh::workspace::State {
            archived_session_ids: vec!["session-b1".into()],
            ..Default::default()
        }));
        assert!(
            matches!(picker.handle_key(KeyCode::Enter.into()), ResumeAction::OpenDsh(row) if row.session_id == "session-b2"),
            "Enter should open the remaining session in the current workspace"
        );
    }
}
