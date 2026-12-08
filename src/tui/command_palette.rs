//! 全局模糊 Command Palette（`Ctrl+P`，TUI-OC-09）。
//!
//! 单一模糊检索面板聚合三类入口：
//! 1. **命令（Commands）**：复用当前模式命令目录（Standalone / Attached / DSH + 本地呈现命令），
//!    执行时统一回流既有提交流程，不绕过 `core.commands` 边界；
//! 2. **快捷动作与设置（Actions & Settings）**：主题/语言/工具卡/Think/工作台/查找/复制/外部编辑器/推理档位；
//! 3. **最近会话（Recent Sessions）**：Standalone 实时列举、Enter 直接切换。

use super::*;

/// 轻量模糊子序列匹配与打分（供 `Ctrl+P` 命令面板与 `@` 文件补全共用）。
///
/// - 空查询返回 `Some(0)`；
/// - 连续精确子串命中获得高基础分（前缀命中再加分）；
/// - 否则按子序列匹配：连续命中、词首/分隔符后命中加分，长跨度轻微扣分。
pub(super) fn fuzzy_score(haystack: &str, query: &str) -> Option<i32> {
    fuzzy_match(haystack, query).map(|(score, _)| score)
}

pub(super) fn fuzzy_match(haystack: &str, query: &str) -> Option<(i32, Vec<usize>)> {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return Some((0, Vec::new()));
    }
    let mut h = String::new();
    let mut source = Vec::new();
    for (offset, ch) in haystack.char_indices() {
        for lower in ch.to_lowercase() {
            source.push(offset);
            h.push(lower);
        }
    }
    if let Some(pos) = h.find(&q) {
        let prefix_bonus = if pos == 0 { 120 } else { 0 };
        let boundary_bonus = if pos > 0 && is_word_sep(h.as_bytes()[pos - 1]) {
            60
        } else {
            0
        };
        let len_penalty = (h.chars().count() as i32).min(120) / 4;
        let start = h[..pos].chars().count();
        let mut hits = source[start..start + q.chars().count()].to_vec();
        hits.dedup();
        return Some((
            10_000 + prefix_bonus + boundary_bonus - pos as i32 - len_penalty,
            hits,
        ));
    }
    let h_chars: Vec<char> = h.chars().collect();
    let mut hi = 0usize;
    let mut score = 100i32;
    let mut hits = Vec::new();
    let mut consecutive = 0i32;
    let mut prev_match: Option<usize> = None;
    for qc in q.chars() {
        let mut found = None;
        while hi < h_chars.len() {
            if h_chars[hi] == qc {
                found = Some(hi);
                hi += 1;
                break;
            }
            hi += 1;
        }
        let pos = found?;
        hits.push(source[pos]);
        if prev_match.is_some_and(|p| p + 1 == pos) {
            consecutive += 1;
            score += 24 + consecutive * 6;
        } else {
            consecutive = 0;
            if let Some(p) = prev_match {
                score -= ((pos - p - 1) as i32).min(20);
            }
        }
        if pos == 0 || is_word_sep_char(h_chars[pos - 1]) {
            score += 32;
        }
        prev_match = Some(pos);
    }
    score -= (h_chars.len() as i32).min(120) / 4;
    hits.dedup();
    Some((score.min(5_000), hits))
}

fn is_word_sep(b: u8) -> bool {
    matches!(b, b'/' | b'\\' | b'-' | b'_' | b' ' | b'.' | b':')
}

fn is_word_sep_char(ch: char) -> bool {
    ch.is_ascii() && is_word_sep(ch as u8)
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(super) enum PaletteGroup {
    Commands,
    Actions,
    Sessions,
}

impl PaletteGroup {
    fn title_key(self) -> &'static str {
        match self {
            Self::Commands => "tui.palette_group_commands",
            Self::Actions => "tui.palette_group_actions",
            Self::Sessions => "tui.palette_group_sessions",
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) enum PaletteAction {
    RunSlash(String),
    FillInput(String),
    ThemePicker,
    Compact,
    ToggleTimeline,
    SetTheme(theme::ThemePreference),
    CycleToolCards,
    ToggleReasoning,
    OpenWorkbench,
    OpenQueue,
    OpenOperations,
    OpenRewind,
    OpenSubagents,
    ToggleDock,
    FocusDock,
    OpenFind,
    CopyLatestReply,
    CopyLatestCode,
    OpenLanguagePicker,
    OpenExternalEditor,
    CycleReasoningEffort,
    SwitchLocalSession(SessionId),
    SwitchHostSession(SessionId),
    SwitchDshSession(Box<crate::dsh::files::DshSessionRow>),
}

#[derive(Clone, Debug)]
pub(super) struct PaletteEntry {
    pub(super) group: PaletteGroup,
    pub(super) label: String,
    pub(super) detail: String,
    pub(super) keywords: String,
    pub(super) action: PaletteAction,
}

pub(super) struct CommandPalette {
    pub(super) query: InputBuffer,
    pub(super) entries: Vec<PaletteEntry>,
    pub(super) selected: usize,
    pub(super) scroll: usize,
    pub(super) dsh_sessions_request: Option<uuid::Uuid>,
    pub(super) dsh_catalog_request: Option<uuid::Uuid>,
}

fn dsh_session_entry(row: crate::dsh::files::DshSessionRow) -> PaletteEntry {
    let title = row
        .title
        .as_deref()
        .filter(|t| !t.trim().is_empty())
        .unwrap_or(row.session_id.as_str())
        .to_owned();
    let detail = if row.workspace_title.trim().is_empty() {
        row.session_id.clone()
    } else {
        format!("{} · {}", row.workspace_title, row.session_id)
    };
    PaletteEntry {
        group: PaletteGroup::Sessions,
        label: title,
        detail,
        keywords: format!("resume session {} {}", row.session_id, row.workspace_title),
        action: PaletteAction::SwitchDshSession(Box::new(row)),
    }
}

impl CommandPalette {
    pub(super) fn new(entries: Vec<PaletteEntry>) -> Self {
        Self {
            query: InputBuffer::default(),
            entries,
            selected: 0,
            scroll: 0,
            dsh_sessions_request: None,
            dsh_catalog_request: None,
        }
    }

    pub(super) fn filtered_indices(&self) -> Vec<usize> {
        let query = self.query.text().trim();
        if query.is_empty() {
            let mut indices: Vec<_> = (0..self.entries.len()).collect();
            indices.sort_by_key(|&index| self.entries[index].group);
            return indices;
        }
        let mut scored: Vec<(i32, usize)> = self
            .entries
            .iter()
            .enumerate()
            .filter_map(|(idx, entry)| {
                let best = [
                    fuzzy_score(&entry.label, query).map(|s| s + 40),
                    fuzzy_score(&entry.detail, query),
                    fuzzy_score(&entry.keywords, query).map(|s| s - 10),
                ]
                .into_iter()
                .flatten()
                .max()?;
                Some((best, idx))
            })
            .collect();
        scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
        scored.into_iter().map(|(_, idx)| idx).collect()
    }

    fn clamp_selection(&mut self, len: usize) {
        if len == 0 {
            self.selected = 0;
            self.scroll = 0;
        } else if self.selected >= len {
            self.selected = len - 1;
        }
    }

    pub(super) fn add_dsh_sessions(&mut self, rows: Vec<crate::dsh::files::DshSessionRow>) {
        self.append_entries(rows.into_iter().take(12).map(dsh_session_entry));
    }

    pub(super) fn add_dsh_commands(
        &mut self,
        commands: Vec<crate::dsh::commands::Command>,
        locale: clat_core::client_ports::presentation::LocaleContext,
    ) {
        let mut replacements = Vec::new();
        for command in commands {
            let text = format!("/{}", command.name);
            let (keywords, action) = if let Some(input) = command.input {
                (input.hint, PaletteAction::FillInput(format!("{text} ")))
            } else {
                (String::new(), PaletteAction::RunSlash(text.clone()))
            };
            let entry = PaletteEntry {
                group: PaletteGroup::Commands,
                label: text,
                detail: super::command_picker::host_command_description(
                    &command.name,
                    command.definition_id.as_deref(),
                    &command.description,
                    &serde_json::Value::Null,
                )
                .render(locale),
                keywords,
                action,
            };
            if let Some(local) = self
                .entries
                .iter_mut()
                .find(|local| local.group == PaletteGroup::Commands && local.label == entry.label)
            {
                *local = entry;
            } else {
                replacements.push(entry);
            }
        }
        self.append_entries(replacements);
    }

    fn append_entries(&mut self, entries: impl IntoIterator<Item = PaletteEntry>) {
        let prior = self.filtered_indices().get(self.selected).copied();
        self.entries.extend(entries);
        let filtered = self.filtered_indices();
        if let Some(index) =
            prior.and_then(|prior| filtered.iter().position(|&index| index == prior))
        {
            self.selected = index;
        }
        self.clamp_selection(filtered.len());
    }

    pub(super) fn paste_filter(&mut self, text: &str) {
        let single = text.replace(['\r', '\n'], " ");
        self.query.insert_str(&single);
        self.selected = 0;
        self.scroll = 0;
    }
}

impl App {
    pub(super) fn open_command_palette(&mut self) {
        if self.native.is_some() {
            self.refresh_palette_native_sessions();
        }
        let entries = self.build_palette_entries();
        self.p1.command_palette = Some(CommandPalette::new(entries));
        self.request_dsh_palette_entries();
    }

    pub(super) fn update_palette_host_sessions(&mut self) {
        if self.p1.command_palette.is_none() {
            return;
        }
        let mut session_entries = Vec::new();
        self.push_palette_sessions(&mut session_entries);
        if let Some(palette) = self.p1.command_palette.as_mut() {
            palette
                .entries
                .retain(|entry| entry.group != PaletteGroup::Sessions);
            palette.entries.extend(session_entries);
            let len = palette.filtered_indices().len();
            palette.clamp_selection(len);
        }
    }

    fn build_palette_entries(&self) -> Vec<PaletteEntry> {
        let mut entries = Vec::new();
        self.push_palette_commands(&mut entries);
        self.push_palette_actions(&mut entries);
        self.push_palette_sessions(&mut entries);
        entries
    }

    fn push_palette_commands(&self, entries: &mut Vec<PaletteEntry>) {
        let mut seen = std::collections::BTreeSet::new();
        self.push_catalog_commands(entries, &mut seen);
        self.push_local_commands(entries, &mut seen);
    }

    fn push_catalog_commands(
        &self,
        entries: &mut Vec<PaletteEntry>,
        seen: &mut std::collections::BTreeSet<String>,
    ) {
        // Standalone 命令目录（来自 core.commands）
        if let Some(app) = &self.application
            && let Ok(catalog) = app.interaction_catalog()
        {
            for cmd in catalog.commands {
                if cmd.unavailable_reason.is_some() || !seen.insert(cmd.name.clone()) {
                    continue;
                }
                let text = format!("/{}", cmd.name);
                let desc = cmd
                    .description_presentation
                    .as_ref()
                    .map(|m| self.locale.render(m))
                    .unwrap_or(cmd.description);
                let action = if cmd.usage.trim().is_empty() || cmd.usage.trim() == text {
                    PaletteAction::RunSlash(text.clone())
                } else {
                    PaletteAction::FillInput(format!("{text} "))
                };
                entries.push(PaletteEntry {
                    group: PaletteGroup::Commands,
                    label: text,
                    detail: desc,
                    keywords: cmd.aliases.join(" "),
                    action,
                });
            }
        } else {
            let dsh_commands;
            let commands = if self.dsh.is_some() {
                dsh_commands = super::dsh_events::dsh_help_commands(self.locale);
                &dsh_commands
            } else {
                &self.discovery.help_commands
            };
            for cmd in commands {
                if !seen.insert(cmd.name.clone()) {
                    continue;
                }
                let text = format!("/{}", cmd.name);
                entries.push(PaletteEntry {
                    group: PaletteGroup::Commands,
                    label: text.clone(),
                    detail: cmd.description.clone(),
                    keywords: String::new(),
                    action: PaletteAction::RunSlash(text),
                });
            }
        }
    }

    fn push_local_commands(
        &self,
        entries: &mut Vec<PaletteEntry>,
        seen: &mut std::collections::BTreeSet<String>,
    ) {
        // 本地呈现命令（/language、/copy、/theme、/editor）
        for (name, desc_key, keywords, action) in [
            (
                "/language",
                "command.language.description",
                "lang zh en locale",
                PaletteAction::OpenLanguagePicker,
            ),
            (
                "/copy",
                "tui.command_copy",
                "clipboard copy reply",
                PaletteAction::CopyLatestReply,
            ),
            (
                "/copy code",
                "tui.copy_usage",
                "clipboard code block",
                PaletteAction::CopyLatestCode,
            ),
            (
                "/theme",
                "tui.command_theme",
                "dark light auto color",
                PaletteAction::ThemePicker,
            ),
            (
                "/editor",
                "tui.command_editor",
                "vim nvim nano external",
                PaletteAction::OpenExternalEditor,
            ),
            (
                "/worktree",
                "worktree.description",
                "git branch worktree",
                PaletteAction::RunSlash("/worktree".into()),
            ),
            (
                "/settings",
                "tui.settings_command",
                "settings preferences options",
                PaletteAction::RunSlash("/settings".into()),
            ),
        ] {
            if seen.insert(name.trim_start_matches('/').to_owned()) {
                entries.push(PaletteEntry {
                    group: PaletteGroup::Commands,
                    label: name.to_owned(),
                    detail: self.locale.text(desc_key).to_owned(),
                    keywords: keywords.to_owned(),
                    action,
                });
            }
        }
    }

    fn push_palette_actions(&self, entries: &mut Vec<PaletteEntry>) {
        for (label_key, keywords, action) in Self::appearance_and_navigation_actions()
            .into_iter()
            .chain(Self::workbench_actions())
        {
            if (action == PaletteAction::ToggleDock && !self.dock_allowed_for_width())
                || (action == PaletteAction::FocusDock && !self.workbench_docked())
                || (action == PaletteAction::OpenQueue && !self.workbench_tab_available(1))
                || (action == PaletteAction::OpenSubagents && !self.workbench_tab_available(7))
                || (matches!(
                    action,
                    PaletteAction::OpenOperations | PaletteAction::OpenRewind
                ) && self.dsh.is_some())
            {
                continue;
            }
            entries.push(PaletteEntry {
                group: PaletteGroup::Actions,
                label: self.locale.text(label_key).to_owned(),
                detail: String::new(),
                keywords: keywords.to_owned(),
                action,
            });
        }
    }

    fn workbench_actions() -> [(&'static str, &'static str, PaletteAction); 7] {
        [
            (
                "tui.palette_action_workbench",
                "workbench git plan quota turns f6",
                PaletteAction::OpenWorkbench,
            ),
            (
                "tui.workbench_queue",
                "queue next turn pending draft",
                PaletteAction::OpenQueue,
            ),
            (
                "tui.workbench_operations",
                "operations audit log history",
                PaletteAction::OpenOperations,
            ),
            (
                "tui.rewind_title",
                "rewind undo edit turn",
                PaletteAction::OpenRewind,
            ),
            (
                "tui.workbench_subagents",
                "subagents workers delegate /sub",
                PaletteAction::OpenSubagents,
            ),
            (
                "tui.dock_toggle",
                "dock sidebar workbench pane",
                PaletteAction::ToggleDock,
            ),
            (
                "tui.dock_focus",
                "focus dock sidebar pane",
                PaletteAction::FocusDock,
            ),
        ]
    }

    fn appearance_and_navigation_actions() -> [(&'static str, &'static str, PaletteAction); 14] {
        [
            (
                "tui.palette_action_timeline_toggle",
                "timeline",
                PaletteAction::ToggleTimeline,
            ),
            (
                "tui.palette_action_theme_picker",
                "theme",
                PaletteAction::ThemePicker,
            ),
            (
                "tui.palette_action_compact_toggle",
                "compact-ui",
                PaletteAction::Compact,
            ),
            (
                "tui.palette_action_theme_dark",
                "theme dark night",
                PaletteAction::SetTheme(theme::ThemePreference::Fixed(theme::ThemeMode::Dark)),
            ),
            (
                "tui.palette_action_theme_light",
                "theme light day",
                PaletteAction::SetTheme(theme::ThemePreference::Fixed(theme::ThemeMode::Light)),
            ),
            (
                "tui.palette_action_theme_auto",
                "theme auto terminal system",
                PaletteAction::SetTheme(theme::ThemePreference::Auto),
            ),
            (
                "tui.palette_action_toggle_cards",
                "tool cards expand collapse ctrl+o",
                PaletteAction::CycleToolCards,
            ),
            (
                "tui.palette_action_toggle_think",
                "think reasoning ctrl+r",
                PaletteAction::ToggleReasoning,
            ),
            (
                "tui.palette_action_find",
                "find search conversation",
                PaletteAction::OpenFind,
            ),
            (
                "tui.palette_action_copy",
                "copy assistant answer alt+c",
                PaletteAction::CopyLatestReply,
            ),
            (
                "tui.palette_action_copy_code",
                "copy code block fenced",
                PaletteAction::CopyLatestCode,
            ),
            (
                "tui.palette_action_language",
                "language locale chinese english",
                PaletteAction::OpenLanguagePicker,
            ),
            (
                "tui.palette_action_editor",
                "editor external vim nano alt+e",
                PaletteAction::OpenExternalEditor,
            ),
            (
                "tui.palette_action_reasoning",
                "reasoning effort thinking shift+tab",
                PaletteAction::CycleReasoningEffort,
            ),
        ]
    }

    fn push_palette_sessions(&self, entries: &mut Vec<PaletteEntry>) {
        if self.dsh.is_some() {
            return;
        }
        if let Some(native) = &self.native {
            for session in native.cached_sessions.iter().take(12) {
                let title = session
                    .title
                    .as_deref()
                    .filter(|t| !t.trim().is_empty())
                    .unwrap_or(session.id.as_str())
                    .to_owned();
                entries.push(PaletteEntry {
                    group: PaletteGroup::Sessions,
                    label: title,
                    detail: session.id.as_str().to_owned(),
                    keywords: format!("resume session {}", session.id.as_str()),
                    action: PaletteAction::SwitchHostSession(session.id.clone()),
                });
            }
            return;
        }
        if self.dsh.is_some() {
            if let Some(home) = crate::dsh::files::dsh_home()
                && let Some(rows) = crate::dsh::files::read_sessions(&home)
            {
                entries.extend(rows.into_iter().take(12).map(dsh_session_entry));
            }
            return;
        }
        let Some(app) = &self.application else {
            return;
        };
        let Ok(sessions) = app.list_sessions() else {
            return;
        };
        for session in sessions.into_iter().take(12) {
            let title = session
                .title
                .as_deref()
                .filter(|t| !t.trim().is_empty())
                .unwrap_or(session.id.as_str())
                .to_owned();
            entries.push(PaletteEntry {
                group: PaletteGroup::Sessions,
                label: title,
                detail: session.id.as_str().to_owned(),
                keywords: format!("resume session {}", session.id.as_str()),
                action: PaletteAction::SwitchLocalSession(session.id),
            });
        }
    }

    pub(super) fn handle_command_palette_key(&mut self, key: KeyEvent) -> bool {
        let Some(palette) = self.p1.command_palette.as_mut() else {
            return false;
        };
        if self.bindings.matches(keymap::Action::Palette, key) {
            self.p1.command_palette = None;
            return true;
        }
        let filtered = palette.filtered_indices();
        palette.clamp_selection(filtered.len());
        match key.code {
            KeyCode::Esc => {
                self.p1.command_palette = None;
            }
            KeyCode::Up => {
                palette.selected = palette.selected.saturating_sub(1);
            }
            KeyCode::Down => {
                if !filtered.is_empty() {
                    palette.selected = (palette.selected + 1).min(filtered.len() - 1);
                }
            }
            KeyCode::Char('n') if key.modifiers == KeyModifiers::CONTROL => {
                if !filtered.is_empty() {
                    palette.selected = (palette.selected + 1).min(filtered.len() - 1);
                }
            }
            KeyCode::Tab => {
                let fill = filtered
                    .get(palette.selected)
                    .map(|&idx| &palette.entries[idx])
                    .and_then(|entry| match &entry.action {
                        PaletteAction::RunSlash(cmd) => Some(cmd.clone()),
                        PaletteAction::FillInput(text) => Some(text.clone()),
                        _ => None,
                    });
                self.p1.command_palette = None;
                if let Some(text) = fill {
                    self.input.clear();
                    self.input.insert_str(&text);
                }
            }
            KeyCode::Enter => {
                let action = filtered
                    .get(palette.selected)
                    .map(|&idx| palette.entries[idx].action.clone());
                self.p1.command_palette = None;
                if let Some(action) = action {
                    self.execute_palette_action(action);
                }
            }
            _ if crate::tui::keys::apply_buffer_edit_key(&mut palette.query, key) => {
                palette.selected = 0;
                palette.scroll = 0;
            }
            KeyCode::Char(ch)
                if !key
                    .modifiers
                    .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
            {
                palette.query.insert_char(ch);
                palette.selected = 0;
                palette.scroll = 0;
            }
            _ => {}
        }
        true
    }

    pub(super) fn palette_shortcut_hints(&self) -> Vec<shortcuts_bar::Hint> {
        use shortcuts_bar::{action_hints, hint, hints};
        let Some(palette) = &self.p1.command_palette else {
            return Vec::new();
        };
        let rows = palette.filtered_indices();
        let mut items = hints(&[("Esc", "tui.shortcuts_close")]);
        if let Some(&index) = rows.get(palette.selected) {
            let action = &palette.entries[index].action;
            let label = if matches!(action, PaletteAction::FillInput(_)) {
                "tui.shortcuts_insert"
            } else {
                "tui.shortcuts_execute"
            };
            items.splice(
                0..0,
                hints(&[("Enter", label), ("↑/↓", "tui.shortcuts_select")]),
            );
            if matches!(
                action,
                PaletteAction::RunSlash(_) | PaletteAction::FillInput(_)
            ) {
                items.insert(3, hint("Tab", "tui.shortcuts_insert"));
            }
            if palette.selected + 1 < rows.len() {
                items.push(hint("Ctrl+N", "tui.shortcuts_next"));
            }
        }
        items.extend(
            action_hints(&self.bindings, keymap::Action::Palette).map(|mut hint| {
                hint.caption = "tui.shortcuts_close";
                hint
            }),
        );
        items
    }

    fn execute_palette_action(&mut self, action: PaletteAction) {
        match action {
            PaletteAction::RunSlash(cmd) => self.dispatch_palette_slash(cmd),
            PaletteAction::FillInput(text) => {
                self.input.clear();
                self.input.insert_str(&text);
            }
            PaletteAction::ThemePicker => self.open_theme_picker(),
            PaletteAction::Compact => self.toggle_compact(),
            PaletteAction::ToggleTimeline => {
                let enabled = !self.appearance.timeline;
                match self
                    .appearance
                    .save(serde_json::json!({"tuiShowTimeline":enabled}))
                {
                    Ok(()) => self.appearance.timeline = enabled,
                    Err(detail) => {
                        self.flash_message(UiMessage::new("common.error").arg("detail", detail))
                    }
                }
            }
            PaletteAction::SetTheme(pref) => self.apply_theme_preference(pref),
            PaletteAction::CycleToolCards => {
                self.card_visibility = self.card_visibility.next();
                self.flash_message(self.card_visibility.presentation());
            }
            PaletteAction::ToggleReasoning => {
                let expanded = self.conversation.toggle_reasoning();
                self.flash_status(if expanded {
                    UiMessage::new("tui.reasoning_open")
                } else {
                    UiMessage::new("tui.reasoning_closed")
                });
            }
            PaletteAction::OpenWorkbench => self.open_or_focus_workbench(),
            PaletteAction::OpenQueue => self.select_workbench_tab(1),
            PaletteAction::OpenOperations => self.select_workbench_tab(5),
            PaletteAction::OpenRewind => self.select_workbench_tab(6),
            PaletteAction::OpenSubagents => self.select_workbench_tab(7),
            PaletteAction::ToggleDock => self.toggle_dock(),
            PaletteAction::FocusDock => self.toggle_dock_focus(),
            PaletteAction::OpenFind => {
                self.discovery.picker = None;
                self.discovery.find = Some(conversation_find::ConversationFind::default());
            }
            PaletteAction::CopyLatestReply => self.copy_latest_assistant(),
            PaletteAction::CopyLatestCode => self.copy_latest_code_block(),
            PaletteAction::OpenLanguagePicker => {
                self.open_language_picker();
            }
            PaletteAction::OpenExternalEditor => self.request_external_editor(),
            PaletteAction::CycleReasoningEffort => {
                if self.dsh.is_some() {
                    self.cycle_dsh_effort();
                } else {
                    self.cycle_thinking_level();
                }
            }
            PaletteAction::SwitchLocalSession(id) => {
                if let Err(error) = self.switch_session(id) {
                    self.flash_status(error);
                }
            }
            PaletteAction::SwitchHostSession(id) => {
                self.submit_native(format!("/resume {}", id.as_str()));
            }
            PaletteAction::SwitchDshSession(row) => {
                self.dsh_adopt_session(session_picker::DshResumeRow::from_source(&row));
            }
        }
    }

    fn dispatch_palette_slash(&mut self, command: String) {
        if self.dsh.is_some() {
            self.dispatch_dsh_command(&command);
        } else if self.native.is_some() {
            self.submit_native(command);
        } else {
            self.execute_standalone_slash_command(&command);
        }
    }

    pub(super) fn draw_command_palette(&mut self, frame: &mut Frame, area: Rect) {
        let Some(palette) = self.p1.command_palette.as_mut() else {
            return;
        };
        let filtered = palette.filtered_indices();
        palette.clamp_selection(filtered.len());
        let (rows, selected) = palette_rows(palette, &filtered, self.locale);
        let layout = DialogSize::List.layout(area, 1, rows.len(), 1);
        self.layout.modal(layout.outer);
        paint_dialog(
            frame,
            layout.outer,
            self.locale.text("tui.palette_title"),
            false,
        );
        frame.render_widget(
            palette_prompt_line(palette.query.text(), self.locale),
            layout.head,
        );
        let visible = usize::from(layout.body.height);
        palette.scroll = keep_palette_selection(palette.scroll, selected, rows.len(), visible);
        let mut rows: Vec<_> = rows
            .into_iter()
            .skip(palette.scroll)
            .take(visible)
            .collect();
        popup::hover_selectable(&mut rows, layout.body, &self.layout);
        frame.render_widget(Paragraph::new(rows), layout.body);
        frame.render_widget(
            popup::shortcut_footer(self.locale.text("tui.palette_footer")),
            layout.footer,
        );
        if layout.head.width > 3 && layout.head.height > 0 {
            let col = UnicodeWidthStr::width(&palette.query.text()[..palette.query.cursor()]);
            let x = layout.head.x + 2 + (col as u16).min(layout.head.width - 3);
            frame.set_cursor_position((x, layout.head.y));
            super::draw_pipeline::note_cursor(x, layout.head.y);
        }
    }
}

fn palette_prompt_line(query_text: &str, locale: LocaleContext) -> Line<'static> {
    let body = if query_text.is_empty() {
        Span::styled(
            locale.text("tui.palette_placeholder").to_owned(),
            theme::style(theme::Role::Dim),
        )
    } else {
        Span::raw(query_text.to_owned())
    };
    Line::from(vec![
        Span::styled(
            glyphs::choose("› ", "> "),
            theme::style(theme::Role::Warning),
        ),
        body,
    ])
}

fn palette_rows(
    palette: &CommandPalette,
    filtered: &[usize],
    locale: LocaleContext,
) -> (Vec<Line<'static>>, usize) {
    let mut lines = Vec::new();
    let mut selected = 0;
    let mut last_group = None;
    for (pos, &idx) in filtered.iter().enumerate() {
        let entry = &palette.entries[idx];
        if last_group != Some(entry.group) {
            last_group = Some(entry.group);
            lines.push(Line::styled(
                locale.text(entry.group.title_key()),
                theme::style(theme::Role::Dim),
            ));
        }
        let active = pos == palette.selected;
        if active {
            selected = lines.len();
        }
        let row = if entry.detail.is_empty() {
            format!("  {}", entry.label)
        } else {
            format!("  {}  ·  {}", entry.label, entry.detail)
        };
        lines.push(popup::selectable_row(&row, palette.query.text(), active));
    }
    if lines.is_empty() {
        lines.push(Line::styled(
            locale.text("tui.palette_empty"),
            theme::style(theme::Role::Dim),
        ));
    }
    (lines, selected)
}

fn keep_palette_selection(offset: usize, selected: usize, count: usize, visible: usize) -> usize {
    let visible = visible.max(1);
    offset.clamp(
        selected_window_start(selected, count, visible),
        selected.min(count.saturating_sub(visible)),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fuzzy_score_prefers_exact_prefix_and_matches_subsequences() {
        let prefix = fuzzy_score("src/tui/markdown.rs", "src/tui").unwrap();
        let substr = fuzzy_score("src/tui/markdown.rs", "markdown").unwrap();
        let subseq = fuzzy_score("src/tui/markdown.rs", "stmd").unwrap();
        assert!(prefix > substr);
        assert!(substr > subseq);
        assert!(fuzzy_score("src/tui/markdown.rs", "zzz").is_none());
    }

    #[test]
    fn early_abort_tracker_restores_only_when_user_cancelled_before_any_output() {
        let mut tracker = EarlyAbortTracker::default();
        // 1. 尚无输出时用户取消 → 取回原提示词并清空。
        tracker.arm("fix the typo".into());
        assert_eq!(
            tracker.take_if_early_cancelled(true).as_deref(),
            Some("fix the typo")
        );
        assert_eq!(tracker.take_if_early_cancelled(true), None);

        // 2. 已产生输出后取消 → 绝不取回。
        tracker.arm("already answered".into());
        tracker.mark_output();
        assert_eq!(tracker.take_if_early_cancelled(true), None);

        // 3. 非本端取消（例如其他端/外部中断）→ 不取回。
        tracker.arm("other cancel".into());
        assert_eq!(tracker.take_if_early_cancelled(false), None);
    }

    #[cfg(feature = "runtime-tests")]
    #[test]
    fn ctrl_p_opens_fuzzy_palette_executes_theme_action_and_early_abort_preserves_new_draft() {
        let mut harness = crate::tui::snapshot_tests::Harness::trusted("p1-palette", 80, 24);
        // Ctrl+P 打开面板，模糊输入 "tlight" 匹配 "Theme: Light" 并回车生效。
        harness.key_with_modifiers(KeyCode::Char('p'), KeyModifiers::CONTROL);
        assert!(harness.app.p1.command_palette.is_some());
        for ch in "tlight".chars() {
            harness.key(KeyCode::Char(ch));
        }
        harness.key(KeyCode::Enter);
        assert!(harness.app.p1.command_palette.is_none());
        assert_eq!(theme::current_mode(), theme::ThemeMode::Light);

        // 提前打断取回：若用户在 run 期间已经键入新草稿，原提示词前置拼接且不覆盖新草稿。
        harness.app.p1.early_abort.arm("original prompt".into());
        harness.app.input.insert_str("new draft");
        harness.app.restore_early_aborted_prompt(true);
        assert_eq!(harness.app.input.text(), "original prompt\nnew draft");
    }

    #[test]
    fn fuzzy_score_always_ranks_exact_substring_above_long_fuzzy_subsequence() {
        let exact = fuzzy_score("abcdefghijklmnopqrstuv.rs", "abcdefghijklmnopqrstuv").unwrap();
        let fuzzy = fuzzy_score("abcdefghijklmnopqrstu-v.rs", "abcdefghijklmnopqrstuv").unwrap();
        assert!(exact > fuzzy, "exact={exact} must outrank fuzzy={fuzzy}");
    }

    #[test]
    fn early_abort_tracker_token_prevents_stale_failure_from_clearing_newer_run() {
        let mut tracker = EarlyAbortTracker::default();
        let tok1 = tracker.arm("first prompt".into()).unwrap();
        let tok2 = tracker.arm("second prompt".into()).unwrap();
        assert_ne!(tok1, tok2);
        // 迟到的旧提交失败只按令牌清理，不得误清新一轮。
        tracker.clear_if_token(tok1);
        assert_eq!(
            tracker.take_if_early_cancelled(true).as_deref(),
            Some("second prompt")
        );
    }

    #[cfg(feature = "runtime-tests")]
    #[test]
    fn p1_audit_regression_overlay_priority_permission_review_and_palette_draft_safety() {
        use std::sync::mpsc;

        let mut harness = crate::tui::snapshot_tests::Harness::trusted("p1-audit-reg", 80, 24);

        // P1-5 & P2-7：输入框已有草稿 + 粘贴块 + 撤销栈时，命令面板执行 /help 与打开语言选择器都不损坏草稿。
        harness.app.input.insert_str("keep me ");
        let long_paste = (1..=8)
            .map(|i| format!("payload-line-{i}"))
            .collect::<Vec<_>>()
            .join("\n");
        harness
            .app
            .input
            .insert_paste_localized(&long_paste, harness.app.locale);
        let before_text = harness.app.input.text().to_owned();
        let before_expanded = harness.app.input.expanded_text();

        harness
            .app
            .execute_palette_action(PaletteAction::RunSlash("/help".into()));
        assert!(harness.app.info_dialog.is_some());
        harness.key(KeyCode::Esc);
        assert_eq!(harness.app.input.text(), before_text);
        assert_eq!(harness.app.input.expanded_text(), before_expanded);

        harness
            .app
            .execute_palette_action(PaletteAction::OpenLanguagePicker);
        assert!(harness.app.language_picker.is_some());
        harness.key(KeyCode::Esc);
        assert_eq!(harness.app.input.text(), before_text);

        // P1-1：命令面板打开时异步到达审批请求，面板让位于审批且 Enter 路由给审批。
        harness.key_with_modifiers(KeyCode::Char('p'), KeyModifiers::CONTROL);
        assert!(harness.app.command_palette_active());
        let (tx, rx) = mpsc::channel();
        harness.event(UiEvent::Worker(WorkerMessage::PermissionRequest {
            request: PermissionRequest {
                tool: "write_file".into(),
                effect: crate::ToolEffect::Write,
                reason: "audit test".into(),
                arguments: serde_json::json!({"path": "a.rs", "content": "fn main() {}\n"}),
                call_id: "call-audit-1".into(),
            },
            decision_tx: tx,
        }));
        assert!(!harness.app.command_palette_active());
        let screen = harness.draw_projection();
        assert!(!screen.contains("Command Palette"));
        // P1-2：Ctrl+F 切换布局时重置审阅进度，重绘前禁止直接确认。
        harness.key_with_modifiers(KeyCode::Char('f'), KeyModifiers::CONTROL);
        assert!(
            !harness
                .app
                .pending_permission
                .as_ref()
                .unwrap()
                .reviewed_to_end
        );
        harness.key(KeyCode::Enter);
        assert!(
            rx.try_recv().is_err(),
            "unreviewed after layout toggle must block Enter"
        );
        harness.draw_projection();
        harness.key(KeyCode::Enter);
        assert!(matches!(rx.try_recv(), Ok(PermissionDecision::Allow)));

        // P2-4：长题干 + 多选项 Ask Dock 跟随选中项且允许 Ctrl+F 切换全屏查看题干。
        let (ask_tx, ask_rx) = mpsc::channel();
        let options = (1..=10)
            .map(|i| crate::AskOption {
                label: format!("opt-{i:02}"),
                description: Some(format!("detail for option {i:02}")),
            })
            .collect();
        harness.event(UiEvent::Worker(WorkerMessage::AskUserRequest {
            question: crate::AskQuestion {
                presentation: None,
                question: "Long question header\nline 2\nline 3\nline 4\nline 5".into(),
                options,
                allow_custom: true,
            },
            answer_tx: ask_tx,
        }));
        for _ in 0..9 {
            harness.key(KeyCode::Down);
        }
        let ask_screen = harness.draw_projection();
        assert!(
            ask_screen.contains("opt-10"),
            "selected option must stay in viewport"
        );
        harness.key_with_modifiers(KeyCode::Char('f'), KeyModifiers::CONTROL);
        assert!(harness.app.pending_ask_user.as_ref().unwrap().fullscreen);
        harness.draw_projection();
        harness.key(KeyCode::Home);
        harness.draw_projection();
        harness.key(KeyCode::Enter);
        assert!(ask_rx.try_recv().is_err());
        assert!(harness.draw_projection().contains("opt-10"));
        harness.key(KeyCode::Enter);
        assert!(
            matches!(ask_rx.try_recv(), Ok(crate::AskAnswer::Selected(label)) if label == "opt-10")
        );
    }
}
