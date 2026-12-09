//! Selecting a row fills input; Enter on an already complete command submits normally.
use super::*;
use clat_core::client_ports::presentation::PresentedText;
use serde_json::Value;

/// One frontend-only discovery state: shared help catalog, picker and find panel.
#[derive(Default)]
pub(super) struct DiscoveryUi {
    pub(super) help_commands: Vec<CommandInfo>,
    pub(super) picker: Option<CommandPicker>,
    pub(super) find: Option<conversation_find::ConversationFind>,
}

impl DiscoveryUi {
    pub(super) fn reset_transient(&mut self) {
        self.find = None;
        self.picker = None;
    }

    pub(super) fn reset_conversation(
        &mut self,
        replay: &[crate::session::replay::ReplayEvent],
    ) -> conversation::ConversationModel {
        self.reset_transient();
        conversation::ConversationModel::from_replay(replay)
    }
}

#[derive(Clone)]
struct Choice {
    text: String,
    label: PresentedText,
    description: PresentedText,
    hint: PresentedText,
    aliases: String,
    unavailable: bool,
    skill: bool,
}

pub(super) struct CommandPicker {
    choices: Vec<Choice>,
    query: String,
    selected: usize,
    request: u64,
    status: PresentedText,
    skills_only: bool,
    previewable_skills: std::collections::BTreeSet<String>,
}

fn skill_command(name: &str) -> bool {
    name.eq_ignore_ascii_case("skill") || name.eq_ignore_ascii_case("skills")
}

fn skill_argument(query: &str) -> Option<&str> {
    let (name, argument) = query.split_once([' ', '\t'])?;
    skill_command(name).then(|| argument.trim_start_matches([' ', '\t']))
}

fn picker_query(input: &str) -> Option<&str> {
    // The Host-attached TUI has a separate management command at this spelling.
    let query = input
        .strip_prefix('/')
        .filter(|query| *query != "skill manage")?;
    let word = skill_argument(query).unwrap_or(query);
    word.chars()
        .all(|ch| ch.is_alphanumeric() || ch == '-' || ch == '_')
        .then_some(query)
}

impl CommandPicker {
    pub(super) fn new(request: u64) -> Self {
        let mut choices = local_choices();
        // 远端目录尚未到达或 Host 已掉线时，保留本地脱离命令 /quit（别名 exit），
        // 避免离线输入 /exit 无法补全或被弹窗吞掉；远端目录加载成功后 load() 会清空重填。
        choices.push(Choice {
            text: "/quit ".into(),
            label: "/quit".into(),
            description: UiMessage::new("command.quit.description").into(),
            hint: "/quit".into(),
            aliases: "exit".into(),
            unavailable: false,
            skill: false,
        });
        Self {
            choices,
            query: String::new(),
            selected: 0,
            request,
            status: UiMessage::new("tui.commands_loading").into(),
            skills_only: false,
            previewable_skills: Default::default(),
        }
    }

    pub(super) fn load(&mut self, catalog: &Value) {
        self.choices.clear();
        self.load_commands(catalog);
        self.load_skills(catalog);
        self.load_absent_features(catalog);
        self.choices.extend(local_choices());
        self.status = UiMessage::new("tui.commands_empty").into();
    }

    fn load_dsh(
        &mut self,
        catalog: Result<crate::dsh::commands::Catalog, crate::dsh::client::DshApiError>,
        local: &[CommandInfo],
    ) {
        self.choices = local
            .iter()
            .map(|entry| Choice {
                text: format!("/{} ", entry.name),
                label: format!("/{}", entry.name).into(),
                description: entry.description.clone().into(),
                hint: PresentedText::default(),
                aliases: entry.aliases.join(" "),
                unavailable: false,
                skill: false,
            })
            .collect();
        self.status = UiMessage::new(if self.skills_only {
            "tui.dsh_skill_empty"
        } else {
            "tui.commands_empty"
        })
        .into();
        self.previewable_skills.clear();
        let catalog = match catalog {
            Ok(catalog) => catalog,
            Err(error) => {
                self.status = error.to_string().into();
                return;
            }
        };
        let command_names: std::collections::HashSet<_> = catalog
            .commands
            .iter()
            .map(|command| command.name.as_str())
            .collect();
        self.choices
            .retain(|choice| !command_names.contains(choice.text.trim().trim_start_matches('/')));
        for choice in &mut self.choices {
            choice.aliases = choice
                .aliases
                .split_whitespace()
                .filter(|alias| !command_names.contains(alias))
                .collect::<Vec<_>>()
                .join(" ");
        }
        self.choices
            .extend(catalog.commands.iter().take(256).map(|entry| {
                Choice {
                    text: format!("/{} ", entry.name),
                    label: format!("/{}", entry.name).into(),
                    description: host_command_description(
                        &entry.name,
                        entry.definition_id.as_deref(),
                        &entry.description,
                        &Value::Null,
                    ),
                    hint: entry
                        .input
                        .as_ref()
                        .map(|input| input.hint.clone().into())
                        .unwrap_or_default(),
                    aliases: String::new(),
                    unavailable: false,
                    skill: false,
                }
            }));
        match catalog.skills {
            Ok(skills) => self.push_dsh_skills(skills, &command_names),
            Err(error) => self.status = error.to_string().into(),
        }
    }

    fn push_dsh_skills(
        &mut self,
        skills: Vec<crate::dsh::commands::Skill>,
        command_names: &std::collections::HashSet<&str>,
    ) {
        let claimed = self
            .choices
            .iter()
            .flat_map(|choice| {
                std::iter::once(choice.text.trim().trim_start_matches('/'))
                    .chain(choice.aliases.split_whitespace())
            })
            .chain(command_names.iter().copied())
            .map(str::to_owned)
            .collect::<std::collections::HashSet<_>>();
        self.choices.extend(
            skills
                .into_iter()
                .filter(|entry| !claimed.contains(&entry.name))
                .take(256)
                .map(|entry| {
                    let text = format!("/{} ", entry.name);
                    if entry.path.is_some() {
                        self.previewable_skills.insert(text.clone());
                    }
                    let description = if entry.model_invocable == Some(false) {
                        UiMessage::new("tui.dsh_skill_user_only")
                            .arg("description", entry.description)
                            .into()
                    } else {
                        entry.description.into()
                    };
                    Choice {
                        text,
                        label: format!("/{}", entry.name).into(),
                        description,
                        hint: PresentedText::default(),
                        aliases: String::new(),
                        unavailable: false,
                        skill: true,
                    }
                }),
        );
    }

    fn load_commands(&mut self, catalog: &Value) {
        for entry in catalog["commands"]
            .as_array()
            .into_iter()
            .flatten()
            .take(256)
        {
            if let Some(name) = entry["name"].as_str() {
                self.choices.push(Choice {
                    aliases: entry["aliases"]
                        .as_array()
                        .map(|a| {
                            a.iter()
                                .filter_map(Value::as_str)
                                .collect::<Vec<_>>()
                                .join(" ")
                        })
                        .unwrap_or_default(),
                    unavailable: entry["unavailable_reason"].is_string(),
                    skill: false,
                    text: format!("/{name} "),
                    label: format!("/{name}").into(),
                    description: host_command_description(
                        name,
                        entry["definitionId"].as_str(),
                        entry["description"].as_str().unwrap_or(""),
                        &entry["description_presentation"],
                    ),
                    hint: entry["unavailable_reason"]
                        .as_str()
                        .or_else(|| entry["usage"].as_str())
                        .map(PresentedText::from)
                        .unwrap_or_default(),
                });
            }
        }
    }
    fn load_skills(&mut self, catalog: &Value) {
        for entry in catalog["skills"]["entries"]
            .as_array()
            .into_iter()
            .flatten()
            .take(256)
        {
            if let Some(name) = entry["name"].as_str() {
                self.choices.push(Choice {
                    aliases: String::new(),
                    unavailable: false,
                    skill: true,
                    text: format!("/skill {name} "),
                    label: UiMessage::new("tui.skill_choice").arg("name", name).into(),
                    description: PresentedText {
                        raw: entry["description"].as_str().unwrap_or("").into(),
                        presentation: serde_json::from_value(
                            entry["description_presentation"].clone(),
                        )
                        .ok(),
                    },
                    hint: format!(
                        "{}{}",
                        entry["source"].as_str().unwrap_or("host"),
                        if entry["requires_execution"] == true {
                            " · requires-execution"
                        } else {
                            ""
                        }
                    )
                    .into(),
                });
            }
        }
    }
    fn load_absent_features(&mut self, catalog: &Value) {
        for name in [
            "skills",
            "memory",
            "subagent",
            "mcp_adapter",
            "plan_mode",
            "goal",
            "task",
            "jobs",
            "scheduler",
            "development",
            "draft_images",
            "project_instructions",
            "utility_model",
            "view_image",
        ] {
            let id = format!("builtin.{name}");
            let value = &catalog["builtin_availability"][&id];
            if value["enabled"] != false {
                continue;
            }
            let reason = PresentedText {
                raw: String::new(),
                presentation: serde_json::from_value(value["reason"].clone()).ok(),
            };
            self.choices.push(Choice {
                text: String::new(),
                label: UiMessage::new(&format!("extension.builtin.{name}.name")).into(),
                description: reason.clone(),
                hint: reason,
                aliases: String::new(),
                unavailable: true,
                skill: false,
            });
        }
    }

    fn filtered(&self) -> Vec<&Choice> {
        let query = self.query.to_lowercase();
        let bare_skill = skill_command(&query);
        let argument = skill_argument(&query);
        let skill_query = if bare_skill {
            ""
        } else {
            argument.unwrap_or(&query)
        };
        let mut choices: Vec<_> = self
            .choices
            .iter()
            .filter(|entry| {
                if self.skills_only && !entry.skill {
                    return false;
                }
                if !entry.skill && (bare_skill || argument.is_some()) {
                    return bare_skill
                        && (entry.text.trim() == "/skill"
                            || entry.aliases.split_whitespace().any(|alias| alias == query));
                }
                let needle = if entry.skill { skill_query } else { &query };
                format!("{} {} {}", entry.label, entry.description, entry.aliases)
                    .to_lowercase()
                    .contains(needle)
            })
            .collect();
        choices.sort_by_key(|entry| {
            let text = entry
                .text
                .trim()
                .trim_start_matches('/')
                .trim_start_matches("skill ")
                .to_lowercase();
            let needle = if entry.skill { skill_query } else { &query };
            if text == needle {
                (entry.skill, 0)
            } else if text.starts_with(needle) {
                (entry.skill, 1)
            } else {
                (entry.skill, 2)
            }
        });
        choices
    }

    fn move_selection(&mut self, down: bool) {
        let count = self.filtered().len();
        if count > 0 {
            self.selected = (self.selected + if down { 1 } else { count - 1 }) % count;
        }
    }

    fn selected_text(&self) -> Option<String> {
        self.filtered()
            .get(self.selected)
            .filter(|entry| !entry.unavailable)
            .map(|entry| entry.text.clone())
    }

    fn selected_command_matches(&self, input: &str) -> bool {
        self.filtered().get(self.selected).is_some_and(|entry| {
            !entry.unavailable
                && !entry.skill
                && (entry.text.trim() == input
                    || input.strip_prefix('/').is_some_and(|name| {
                        entry.aliases.split_whitespace().any(|alias| alias == name)
                    }))
        })
    }

    fn previewable_skill(&self) -> Option<&str> {
        let choices = self.filtered();
        let selected = choices.get(self.selected)?;
        (selected.skill && self.previewable_skills.contains(&selected.text))
            .then(|| selected.text.trim().trim_start_matches('/'))
    }

    fn enter_executes(&self, input: &str) -> bool {
        if self.skills_only {
            return false;
        }
        let trimmed = input.trim();
        trimmed.strip_prefix('/').is_some_and(skill_command)
            || self.selected_command_matches(input)
            || (self.filtered().is_empty() && trimmed.starts_with('/') && trimmed.len() > 1)
    }
}

impl App {
    pub(super) fn command_shortcut_hints(&self) -> Vec<shortcuts_bar::Hint> {
        use shortcuts_bar::hints;
        let mut items = hints(&[("Esc", "tui.shortcuts_close")]);
        let Some(picker) = &self.discovery.picker else {
            return items;
        };
        let can_insert = picker.selected_text().is_some();
        if picker.enter_executes(self.input.text()) {
            items.insert(0, shortcuts_bar::hint("Enter", "tui.shortcuts_execute"));
        } else if can_insert {
            items.insert(0, shortcuts_bar::hint("Enter", "tui.shortcuts_insert"));
        }
        if picker.filtered().len() > 1 {
            items.push(shortcuts_bar::hint("↑/↓", "tui.shortcuts_select"));
        }
        if can_insert {
            items.push(shortcuts_bar::hint("Tab", "tui.shortcuts_insert"));
        }
        if picker.previewable_skill().is_some() {
            items.push(shortcuts_bar::hint("F2", "tui.dsh_skill_preview_action"));
        }
        items
    }

    pub(super) fn open_dsh_skill_picker(&mut self, query: &str) {
        if !self.request_dsh_commands(Some(self.input.generation())) {
            self.flash_message(UiMessage::new("tui.dsh_no_session"));
            return;
        }
        let mut picker = CommandPicker::new(self.input.generation());
        picker.skills_only = true;
        picker.query = query.to_owned();
        self.discovery.picker = Some(picker);
    }

    pub(super) fn dsh_skill_preview_matches(&self, skill: &str, request: u64) -> bool {
        self.discovery.picker.as_ref().is_some_and(|picker| {
            picker.request == request && picker.previewable_skill() == Some(skill)
        })
    }

    pub(super) fn open_command_picker(&mut self) {
        let request = self.input.generation();
        if self.dsh.is_some() {
            self.discovery.picker = self
                .request_dsh_commands(Some(request))
                .then(|| CommandPicker::new(request));
            return;
        }
        let mut picker = CommandPicker::new(request);
        if self.native.is_some() {
            if let Err(error) = self.request_command_discovery(request) {
                picker.status = error.into();
            }
        } else if let Some(app) = &self.application {
            match app
                .interaction_catalog()
                .map_err(|e| e.to_string())
                .and_then(|value| serde_json::to_value(value).map_err(|error| error.to_string()))
            {
                Ok(value) => picker.load(&value),
                Err(error) => picker.status = error.to_string().into(),
            }
        }
        self.discovery.picker = Some(picker);
    }

    pub(super) fn dsh_picker_loaded(
        &mut self,
        request: u64,
        result: Result<crate::dsh::commands::Catalog, crate::dsh::client::DshApiError>,
        local: &[CommandInfo],
    ) {
        if let Some(picker) = &mut self.discovery.picker
            && picker.request == request
        {
            picker.load_dsh(result, local);
        }
    }

    pub(super) fn discovery_loaded(
        &mut self,
        epoch: u64,
        selection: u64,
        request: u64,
        result: Result<Value, String>,
    ) {
        if !self.native_discovery_matches(epoch, selection) {
            return;
        }
        if let Some(picker) = &mut self.discovery.picker
            && picker.request == request
        {
            match result {
                Ok(value) => picker.load(&value),
                Err(error) => picker.status = error.into(),
            }
        }
    }

    pub(super) fn handle_command_picker_key(&mut self, key: KeyEvent) -> bool {
        let Some(picker) = self.discovery.picker.as_mut() else {
            return false;
        };
        if key
            .modifiers
            .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
            || (key.code == KeyCode::Enter && key.modifiers.contains(KeyModifiers::SHIFT))
        {
            return false;
        }
        match key.code {
            KeyCode::F(2) if self.dsh.is_some() => {
                if let Some(skill) = picker.previewable_skill().map(str::to_owned) {
                    let request = picker.request;
                    self.fetch_dsh_skill_preview(skill, request);
                    return true;
                }
                false
            }
            KeyCode::Backspace if picker.skills_only => {
                picker.query.pop();
                picker.selected = 0;
                true
            }
            KeyCode::Char(ch) if picker.skills_only && !ch.is_control() => {
                picker.query.push(ch);
                picker.selected = 0;
                true
            }
            KeyCode::Up | KeyCode::Down => {
                picker.move_selection(key.code == KeyCode::Down);
                true
            }
            KeyCode::Enter | KeyCode::Tab => {
                // 裸 /skill(/skills)（无参数）本身是完整命令——空参打开技能
                // 对话框；Enter 必须提交而不是把候选技能名填进参数位
                // （CI 43693098030，skills_dialog_snapshot）。
                if key.code == KeyCode::Enter && picker.enter_executes(self.input.text()) {
                    self.discovery.picker = None;
                    return false;
                }
                let text = picker.selected_text();
                if let Some(text) = text {
                    self.input.clear();
                    self.input.insert_str(&text);
                    self.discovery.picker = None;
                }
                true
            }
            KeyCode::Esc => {
                self.discovery.picker = None;
                true
            }
            _ => false,
        }
    }

    pub(super) fn update_command_query(&mut self) {
        if self
            .discovery
            .picker
            .as_ref()
            .is_some_and(|picker| picker.skills_only)
        {
            return;
        }
        if let Some(query) = picker_query(self.input.text()) {
            if let Some(picker) = &mut self.discovery.picker {
                picker.query = query.into();
                picker.selected = 0;
            }
        } else {
            self.discovery.picker = None;
        }
    }

    pub(super) fn draw_command_picker(&self, frame: &mut Frame) {
        let Some(picker) = &self.discovery.picker else {
            return;
        };
        // 横向内边距由列表行内部承担，高亮可以覆盖两条边框之间的整行。
        let inner = self.input_area.width.saturating_sub(2) as usize;
        // 每个候选只占一行，视口尽量同时保留当前候选和分组标题。
        let (body, anchor_section_head, anchor) = picker_body(picker, inner, self.locale);
        // 底部键位提示：正文与 footer 之间至少一个分隔空行（空间足够时），
        // footer 用现有对话框 footer 的 Dim 弱化（CMDPOP-1）。footer 自身
        // 超宽时按同一宽度折行（窄屏不截断键位语义）。
        let footer = if picker.skills_only {
            self.locale.text("tui.dsh_skill_keys")
        } else {
            self.locale.text("tui.commands_keys")
        };
        let footer_rows = wrap_text(footer, inner.saturating_sub(MARKER_WIDTH).max(1));
        let chrome = 2 + usize::from(modal_v_pad());
        let wanted = (body.len() + chrome + footer_rows.len() + 1) as u16;
        let rect = above_composer(self.input_area, frame.area(), wanted);
        if rect.height < 3 {
            return;
        }
        let layout = composer_popup_sections(rect, body.len(), footer_rows.len());
        let body_rows = usize::from(layout.body.height);
        let visible_body = viewport_rows(body, body_rows, anchor.min(anchor_section_head), anchor);
        self.layout.modal(rect);
        clear_popup_with_guards(frame, rect);
        frame.render_widget(
            composer_popup_block(self.locale.text(if picker.skills_only {
                "tui.dsh_skill_title"
            } else {
                "tui.commands_title"
            })),
            rect,
        );
        frame.render_widget(Paragraph::new(visible_body), layout.body);
        let mut footer_rows = footer_rows;
        if footer_rows.len() > usize::from(layout.footer.height) {
            footer_rows = vec![self.locale.text("tui.esc_close").trim().to_owned()];
        }
        let footer: Vec<_> = footer_rows
            .into_iter()
            .map(|row| popup::shortcut_footer(&format!("  {row}")))
            .collect();
        frame.render_widget(Paragraph::new(footer), layout.footer);
    }
}

/// 行级视口：全部放得下时全显；否则从“锚定区”开始（选中条目与分组头
/// 尽量一起可见），并钳制保证 `anchor` 行落在窗口内（R1-F2）。
fn viewport_rows(
    body: Vec<Line<'static>>,
    budget: usize,
    desired_start: usize,
    anchor: usize,
) -> Vec<Line<'static>> {
    if budget == 0 {
        return Vec::new();
    }
    if body.len() <= budget {
        return body;
    }
    let max_start = body.len() - budget;
    let mut start = desired_start.saturating_sub(2).min(max_start);
    if anchor >= start + budget {
        start = (anchor + 1).saturating_sub(budget).min(max_start);
    }
    body.into_iter().skip(start).take(budget).collect()
}

const MARKER_WIDTH: usize = 2;
const COLUMN_GAP: usize = 3;
const MIN_DESCRIPTION_WIDTH: usize = 8;

fn entry_line(
    choice: &Choice,
    selected: bool,
    inner: usize,
    name_width: usize,
    locale: LocaleContext,
) -> Line<'static> {
    let label = one_line(&choice.label.render(locale));
    let hint = one_line(&choice.hint.render(locale));
    let usage = if choice.unavailable || choice.skill {
        None
    } else {
        hint.strip_prefix(&label)
            .and_then(|suffix| suffix.strip_prefix(' '))
    };
    let (style, secondary) = picker_row_styles(selected);
    let marker = if selected {
        glyphs::prompt_arrow()
    } else {
        "  "
    };
    let mut line = Line::styled(truncate_display_width(marker, inner), style);
    let name = truncate_display_width(&label, name_width);
    let name_style = if selected {
        theme::style(theme::Role::Bold)
    } else {
        Style::default()
    };
    let budget = name_width.saturating_sub(name.width() + 1);
    line.push_span(Span::styled(name, name_style));
    if let Some(arguments) = usage.filter(|_| budget > 0) {
        line.push_span(Span::styled(
            format!(" {}", truncate_display_width(arguments, budget)),
            secondary,
        ));
    }

    let detail_column = MARKER_WIDTH + name_width + COLUMN_GAP;
    if detail_column < inner {
        let description = one_line(&choice.description.render(locale));
        let detail = if choice.unavailable && !hint.is_empty() {
            hint
        } else if hint.is_empty() || hint == label || hint == description || usage.is_some() {
            description
        } else if description.is_empty() {
            hint
        } else {
            format!("{description} · {hint}")
        };
        line.push_span(Span::raw(
            " ".repeat(detail_column.saturating_sub(line.width())),
        ));
        line.push_span(Span::styled(
            truncate_display_width(&detail, inner - detail_column),
            secondary,
        ));
    }
    if selected {
        line.push_span(Span::raw(" ".repeat(inner.saturating_sub(line.width()))));
    }
    line
}

fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn picker_row_styles(selected: bool) -> (Style, Style) {
    let palette = theme::current();
    if !selected {
        return (Style::default(), palette.muted());
    }
    let selection = palette.selection();
    if palette.is_bandless() {
        (selection, Style::default())
    } else {
        (
            selection.remove_modifier(ratatui::style::Modifier::BOLD),
            palette.muted(),
        )
    }
}

fn command_column(inner: usize) -> usize {
    let available = inner.saturating_sub(MARKER_WIDTH);
    if available < MIN_DESCRIPTION_WIDTH * 2 + COLUMN_GAP {
        return available;
    }
    (inner / 4)
        .clamp(18, 34)
        .min(available - COLUMN_GAP - MIN_DESCRIPTION_WIDTH)
}

fn local_choices() -> Vec<Choice> {
    let mut choices: Vec<_> = clat_core::client_ports::presentation::client_commands()
        .into_iter()
        .map(|command| Choice {
            text: format!("/{} ", command.name),
            label: format!("/{}", command.name).into(),
            description: UiMessage::new(&format!("command.{}.description", command.name)).into(),
            hint: "".into(),
            aliases: String::new(),
            unavailable: false,
            skill: false,
        })
        .collect();
    for (command, description) in [
        ("/worktree", "worktree.description"),
        ("/settings", "tui.settings_command"),
    ] {
        choices.push(Choice {
            text: command.into(),
            label: command.into(),
            description: UiMessage::new(description).into(),
            hint: "".into(),
            aliases: String::new(),
            unavailable: false,
            skill: false,
        });
    }
    choices.push(Choice {
        text: "/share-session ".into(),
        label: "/share-session".into(),
        description: UiMessage::new("input.share_command_hint").into(),
        hint: "/share-session [N]".into(),
        aliases: String::new(),
        unavailable: false,
        skill: false,
    });
    choices.push(Choice {
        text: "/copy ".into(),
        label: "/copy".into(),
        description: UiMessage::new("tui.command_copy").into(),
        hint: "/copy [code]".into(),
        aliases: "code".into(),
        unavailable: false,
        skill: false,
    });
    choices.push(Choice {
        text: "/theme".into(),
        label: "/theme".into(),
        description: UiMessage::new("tui.command_theme").into(),
        hint: UiMessage::new("tui.theme_usage").into(),
        aliases: "auto dark light clat-night clat-day tokyo-night rose-pine oscura terminal".into(),
        unavailable: false,
        skill: false,
    });
    choices.push(Choice {
        text: "/compact-ui".into(),
        label: "/compact-ui".into(),
        description: UiMessage::new("tui.palette_action_compact_toggle").into(),
        hint: "/ui compact".into(),
        aliases: "ui compact".into(),
        unavailable: false,
        skill: false,
    });
    choices.push(Choice {
        text: "/editor".into(),
        label: "/editor".into(),
        description: UiMessage::new("tui.command_editor").into(),
        hint: if cfg!(target_os = "macos") {
            "/editor".into()
        } else {
            "Alt+E".into()
        },
        aliases: "vim nvim nano".into(),
        unavailable: false,
        skill: false,
    });
    choices
}

fn picker_body(
    picker: &CommandPicker,
    inner: usize,
    locale: LocaleContext,
) -> (Vec<Line<'static>>, usize, usize) {
    let filtered = picker.filtered();
    let first = picker
        .selected
        .saturating_sub(5)
        .min(filtered.len().saturating_sub(8));
    let choices = &filtered[first.min(filtered.len())..];
    let choices = &choices[..choices.len().min(8)];
    let name_width = command_column(inner);
    let mut body = Vec::new();
    let mut section = None;
    let mut anchor = 0;
    let mut section_head = 0;
    let mut selected_section_head = 0;
    for (index, choice) in choices.iter().enumerate() {
        let selected = first + index == picker.selected;
        if section != Some(choice.skill) {
            section = Some(choice.skill);
            section_head = body.len();
            body.push(Line::styled(
                format!(
                    "  {}",
                    locale.text(if choice.skill {
                        "tui.skills"
                    } else {
                        "tui.commands"
                    })
                ),
                theme::style(theme::Role::Faint),
            ));
        }
        if selected {
            anchor = body.len();
            selected_section_head = section_head;
        }
        body.push(entry_line(choice, selected, inner, name_width, locale));
    }
    if body.is_empty() {
        body.push(Line::from(picker.status.render(locale)));
    }
    (body, selected_section_head, anchor)
}

/// Official Web replaces these host descriptions locally. The host catalog
/// itself stays English. A different `definitionId` keeps the host text.
pub(super) fn host_command_description(
    name: &str,
    definition_id: Option<&str>,
    raw: &str,
    presentation: &Value,
) -> PresentedText {
    const FACES: &[(&str, &str, &str)] = &[
        (
            "compact",
            "@deepseek-ai/dsh-command-compact",
            "tui.dsh_builtin_compact",
        ),
        (
            "export",
            "@deepseek-ai/dsh-session-log-export",
            "tui.dsh_builtin_export",
        ),
        (
            "feedback",
            "@deepseek-ai/dsh-command-feedback",
            "tui.dsh_builtin_feedback",
        ),
        (
            "goal",
            "@deepseek-ai/dsh-command-goal",
            "tui.dsh_builtin_goal",
        ),
        (
            "permission",
            "@deepseek-ai/dsh-permission-presets",
            "tui.dsh_builtin_permission",
        ),
        ("plan", "@deepseek-ai/dsh-plan-mode", "tui.dsh_builtin_plan"),
    ];
    let known = FACES.iter().find(|(command, id, _)| match definition_id {
        Some(got) => got == *id,
        None => name == *command,
    });
    if let Some((_, _, key)) = known {
        return UiMessage::new(key).into();
    }
    PresentedText {
        raw: raw.to_owned(),
        presentation: serde_json::from_value(presentation.clone()).ok(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn host_builtin_descriptions_follow_the_interface_language() {
        use clat_core::client_ports::presentation::{Locale, LocaleContext};
        let face = host_command_description(
            "plan",
            Some("@deepseek-ai/dsh-plan-mode"),
            "Enter or leave plan mode",
            &Value::Null,
        );
        assert_eq!(
            face.render(LocaleContext::new(Locale::English)),
            "Enter or leave plan mode"
        );
        assert_eq!(
            face.render(LocaleContext::new(Locale::Simplified)),
            "进入或退出计划模式"
        );
        assert_eq!(
            face.render(LocaleContext::new(Locale::Traditional)),
            "進入或退出計劃模式"
        );
        assert!(
            host_command_description(
                "plan",
                Some("@example/other-plan"),
                "Custom plan",
                &Value::Null
            )
            .render(LocaleContext::new(Locale::Simplified))
            .contains("Custom")
        );
        assert!(
            host_command_description("alma-send-file", None, "Send a file", &Value::Null)
                .render(LocaleContext::new(Locale::Simplified))
                .contains("Send a file")
        );
    }

    #[test]
    fn command_picker_local_commands_use_their_own_descriptions() {
        let locale = LocaleContext::default();
        let choices = local_choices();
        for (command, key) in [
            ("/language", "command.language.description"),
            ("/licenses", "command.licenses.description"),
            ("/share-session", "input.share_command_hint"),
        ] {
            let choice = choices
                .iter()
                .find(|choice| choice.text.trim() == command)
                .unwrap();
            assert_eq!(choice.description.render(locale), locale.text(key));
        }
    }

    #[test]
    fn absent_builtin_choices_explain_unavailability_and_cannot_submit() {
        let mut picker = CommandPicker::new(1);
        picker.load(&json!({"commands":[],"builtin_availability":{
            "builtin.plan_mode":{"enabled":false,"reason":UiMessage::new("extension.disabled_builtin").arg("id","planning")}
        }}));
        picker.selected = picker
            .filtered()
            .iter()
            .position(|choice| {
                choice
                    .label
                    .presentation
                    .as_ref()
                    .is_some_and(|p| p.key == "extension.builtin.plan_mode.name")
            })
            .unwrap();
        assert!(picker.selected_text().is_none());
        assert!(!picker.selected_command_matches("/plan"));
        assert!(
            picker.filtered()[picker.selected]
                .hint
                .presentation
                .is_some()
        );
    }
    #[test]
    fn exact_submit_requires_selected_available_command_not_skill_or_prefix() {
        let mut picker = CommandPicker::new(1);
        picker.load(&json!({"commands":[{"name":"quit", "aliases":["exit"]}],
            "skills":{"entries":[{"name":"audit"}]}}));
        assert!(picker.selected_command_matches("/quit"));
        assert!(picker.selected_command_matches("/exit"));
        assert!(!picker.selected_command_matches("/qui"));
        assert!(!picker.selected_command_matches("/exit later"));
        assert!(!picker.selected_command_matches("/quit\n"));
        picker.query = "audit".into();
        assert!(!picker.selected_command_matches("/skill audit"));
        picker.load(&json!({"commands":[{"name":"quit", "unavailable_reason":"busy"}]}));
        picker.query.clear();
        assert!(!picker.selected_command_matches("/quit"));
    }

    #[test]
    fn skill_command_lists_all_skills_and_filters_after_space() {
        let mut picker = CommandPicker::new(1);
        picker.load(
            &json!({"commands":[{"name":"skill","aliases":["skills"]},{"name":"mcp"}],
            "skills":{"entries":[
                {"name":"clat-upgrade-check","description":"检查升级"},
                {"name":"audit","description":"Review code"}
            ]}}),
        );
        for text in ["/skill", "/skills", "/skill "] {
            picker.query = picker_query(text).unwrap().into();
            assert!(
                picker
                    .filtered()
                    .iter()
                    .any(|row| row.text == "/skill clat-upgrade-check ")
            );
            assert!(
                picker
                    .filtered()
                    .iter()
                    .any(|row| row.text == "/skill audit ")
            );
        }
        for text in ["/skill upgrade", "/skills 检查"] {
            picker.query = picker_query(text).unwrap().into();
            assert_eq!(picker.filtered().len(), 1);
            assert_eq!(
                picker.selected_text().as_deref(),
                Some("/skill clat-upgrade-check ")
            );
            assert!(!picker.selected_command_matches(text));
        }
        assert!(picker_query("/skill manage").is_none());
        assert!(picker_query("/skill manage list").is_none());
        assert!(picker_query("/mcp codegraph").is_none());
    }

    #[test]
    fn discovery_selects_text_not_execution_and_filters_skills() {
        let mut picker = CommandPicker::new(1);
        picker.load(&json!({"commands":[{"name":"goal", "description":"continue"}],
            "skills":{"entries":[{"name":"中文审计", "source":"project", "requires_execution":true}]}}));
        assert_eq!(picker.selected_text().as_deref(), Some("/goal "));
        picker.query = "中文".into();
        assert_eq!(picker.selected_text().as_deref(), Some("/skill 中文审计 "));
        assert!(picker.filtered()[0].hint.contains("requires-execution"));
        picker.query = "none".into();
        picker.move_selection(true);
        assert!(picker.selected_text().is_none());
        picker.load(&json!({"commands":[{"name":"rename", "aliases":["title"], "unavailable_reason":"No active session"}]}));
        picker.query = "title".into();
        assert_eq!(picker.filtered().len(), 1);
        assert!(picker.selected_text().is_none());
        assert!(picker.filtered()[0].hint.contains("No active session"));
        picker.load(&json!({"commands":[{"name":"context", "description":"model tokens"}, {"name":"model"}]}));
        picker.query = "model".into();
        assert_eq!(picker.selected_text().as_deref(), Some("/model "));
    }

    #[test]
    fn offline_command_picker_executes_exit_quit_and_reconnect_on_first_enter() {
        let mut picker = CommandPicker::new(1);
        picker.status = UiMessage::new("tui.host_offline").into();

        // Host 离线未加载远端目录时，/exit 与 /quit 作为本地脱离命令仍可直接匹配并回车执行。
        for (query, input) in [("exit", "/exit"), ("quit", "/quit")] {
            picker.query = query.into();
            picker.selected = 0;
            assert!(
                picker.selected_command_matches(input),
                "{input} should match offline local quit choice"
            );
            assert!(
                picker.enter_executes(input),
                "{input} must execute on first Enter while offline"
            );
        }

        // 无候选匹配且输入了完整命令名（如弹窗提示的 /reconnect）时，Enter 不得被吞掉。
        picker.query = "reconnect".into();
        picker.selected = 0;
        assert!(picker.filtered().is_empty());
        assert!(picker.enter_executes("/reconnect"));

        // 孤零零的 "/" 或明确被服务端标记为 unavailable 的命令，仍禁止误提交。
        picker.query = "no-such-cmd".into();
        assert!(!picker.enter_executes("/"));
        picker.load(&json!({"commands":[{"name":"quit", "unavailable_reason":"busy"}]}));
        picker.query = "quit".into();
        picker.selected = 0;
        assert!(!picker.enter_executes("/quit"));
    }
}
