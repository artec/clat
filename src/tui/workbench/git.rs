//! Background, read-only repository browsing through the core Git service.
use super::*;
use clat_core::client_ports::git_read::GitReadQuery;
use serde_json::{Value, json};

#[derive(Default)]
pub(super) struct GitState {
    dsh_seq: Option<u64>,
    dsh_generation: u64,
    page: GitPage,
    request: String,
    loading: bool,
    failed: bool,
    repository: String,
    branch: String,
    project_name: String,
    rows: Vec<GitRow>,
    files: Vec<Value>,
    detail: String,
    detail_back: GitPage,
    selection: usize,
    offset: std::cell::Cell<usize>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum GitPage {
    #[default]
    Files,
    Repositories,
    Categories,
    Branches,
    History,
    Detail,
}

struct GitRow {
    label: String,
    id: String,
    staged: bool,
    current: bool,
}

impl GitState {
    fn has_header_row(&self) -> bool {
        !self.loading
            && !self.failed
            && matches!(
                self.page,
                GitPage::Files | GitPage::Branches | GitPage::History | GitPage::Repositories
            )
    }

    pub(super) fn click_row(&mut self, visible: usize, clicked: usize) {
        let header = usize::from(self.has_header_row());
        let Some(row_idx) = clicked.checked_sub(header) else {
            return;
        };
        let list_visible = visible.saturating_sub(header);
        if !self.detail()
            && !self.loading
            && !self.failed
            && let Some(index) =
                super::clicked_row(self.selection, self.len(), list_visible, row_idx)
        {
            self.selection = index;
        }
    }

    pub(super) fn shortcut_hints(&self) -> Vec<crate::tui::shortcuts_bar::Hint> {
        use super::shortcuts::{BACK, CLOSE, OPEN, PAGE, SELECT};
        use crate::tui::shortcuts_bar::hints;
        if self.page == GitPage::Detail {
            return hints(&[BACK, PAGE]);
        }
        let escape = if self.page == GitPage::Files {
            CLOSE
        } else {
            BACK
        };
        if self.loading || self.failed {
            hints(&[("r", "tui.shortcuts_retry"), escape])
        } else {
            hints(&[
                OPEN,
                SELECT,
                ("b", "tui.git_branches"),
                ("h", "tui.git_history"),
                ("w", "worktree.title"),
                escape,
            ])
        }
    }
}

impl App {
    /// 打开“变更”页默认直接加载当前项目主仓库（`project`）的当前分支变更文件，
    /// 无需每次先选仓库/分类；按 `b` 切分支、`h` 切历史、`R` 切子仓库。
    pub(super) fn open_workbench_git(&mut self) {
        if self.dsh.is_some() {
            self.open_dsh_changes();
            return;
        }
        let view = self.workbench.as_mut().expect("workbench");
        view.view = View::Git;
        view.git = GitState {
            page: GitPage::Files,
            repository: "project".into(),
            branch: self.layout.branch.clone().unwrap_or_default(),
            project_name: self
                .project
                .root()
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default(),
            ..GitState::default()
        };
        self.git_query(GitReadQuery::Snapshot, json!({"repositoryId": "project"}));
    }

    fn git_query(&mut self, query: GitReadQuery, params: Value) {
        let request = uuid::Uuid::new_v4().to_string();
        let identity = self.native_selection_identity();
        let session = self.session_id.clone();
        let project = self.project.root().to_path_buf();
        let sender = self.event_sender.clone();
        let native = self.native_plugin_context();
        let local = self
            .application
            .as_ref()
            .and_then(|app| app.git_read_client().ok());
        let state = &mut self.workbench.as_mut().expect("workbench").git;
        state.request.clone_from(&request);
        state.loading = true;
        state.failed = false;
        let Some(sender) = sender else {
            state.loading = false;
            state.failed = true;
            return;
        };
        thread::spawn(move || {
            let result = if let Some((client, _, _)) = native {
                client.call(query.rpc_method(), &params)
            } else if identity.is_some() {
                Err(String::new())
            } else if let Some(client) = local {
                client.query(query, params)
            } else {
                Err(String::new())
            };
            let _ = sender.send(UiEvent::GitRead {
                request,
                identity,
                session,
                project,
                result,
            });
        });
    }

    pub(in crate::tui) fn workbench_git_reply(
        &mut self,
        request: &str,
        identity: Option<(u64, u64)>,
        session: Option<SessionId>,
        project: &std::path::Path,
        result: Result<Value, String>,
    ) {
        if self.native_selection_identity() != identity
            || self.session_id != session
            || self.project.root() != project
        {
            return;
        }
        let Some(view) = self
            .workbench
            .as_mut()
            .filter(|view| matches!(view.view, View::Git))
        else {
            return;
        };
        let state = &mut view.git;
        if state.request != request {
            return;
        }
        state.loading = false;
        let (opened_diff, synced_branch, switch_err) = match result {
            Ok(value) => {
                let err = value["switchError"].as_str().map(str::to_owned);
                state.apply_reply(value, self.locale.text("tui.git_diff_unavailable"));
                let diff = state.page == GitPage::Detail && state.detail_back == GitPage::Files;
                let branch = (state.repository == "project" && !state.branch.is_empty())
                    .then(|| state.branch.clone());
                (diff, branch, err)
            }
            Err(_) => {
                state.failed = true;
                (false, None, None)
            }
        };
        if let Some(branch) = synced_branch {
            self.layout.branch = Some(branch);
        }
        if let Some(err) = switch_err {
            self.flash_message(UiMessage::new("tui.git_branch_switch_failed").arg("error", err));
        }
        if opened_diff && self.workbench_docked() {
            self.open_git_diff_in_viewer();
        }
    }

    /// 异步执行 `branch.switch` 并等待完成，随后直接拉取新快照回传至变更列表。
    fn git_switch_branch(&mut self, branch: String) {
        let request = uuid::Uuid::new_v4().to_string();
        let identity = self.native_selection_identity();
        let session = self.session_id.clone();
        let project = self.project.root().to_path_buf();
        let sender = self.event_sender.clone();
        let native = self.native_plugin_context();
        let dev = self
            .application
            .as_ref()
            .and_then(|app| app.development().ok());
        let state = &mut self.workbench.as_mut().expect("workbench").git;
        let repository = state.repository.clone();
        state.request.clone_from(&request);
        state.page = GitPage::Files;
        state.selection = 0;
        state.loading = true;
        state.failed = false;
        let Some(sender) = sender else {
            state.loading = false;
            state.failed = true;
            return;
        };
        thread::spawn(move || {
            let result = run_branch_switch(native, dev, &repository, &branch);
            let _ = sender.send(UiEvent::GitRead {
                request,
                identity,
                session,
                project,
                result,
            });
        });
    }

    /// 停靠窄栏看文件 Diff 时直接转入全屏彩色查看器，关闭后回到原文件列表。
    fn open_git_diff_in_viewer(&mut self) {
        let Some(view) = self.workbench.as_mut() else {
            return;
        };
        let state = &mut view.git;
        let path = state
            .rows
            .get(state.selection)
            .map(|row| row.id.clone())
            .unwrap_or_default();
        let detail = std::mem::take(&mut state.detail);
        state.page = GitPage::Files;
        state.offset.set(0);
        self.layout.viewer = Some(block_viewer::Viewer::open_diff(
            path,
            detail,
            self.locale,
            self.conversation_scroll_from_bottom,
        ));
    }

    pub(super) fn handle_workbench_git_key(&mut self, key: KeyEvent) {
        if key.code == KeyCode::Char('w') && self.dsh.is_none() {
            self.open_worktree_panel();
            return;
        }
        if key.code == KeyCode::Esc {
            self.git_escape();
            return;
        }
        let state = &mut self.workbench.as_mut().expect("workbench").git;
        if state.page == GitPage::Detail {
            match key.code {
                KeyCode::Up | KeyCode::Char('k') => {
                    state.offset.set(state.offset.get().saturating_sub(1))
                }
                KeyCode::Down | KeyCode::Char('j') => {
                    state.offset.set(state.offset.get().saturating_add(1))
                }
                KeyCode::PageUp => state.offset.set(state.offset.get().saturating_sub(10)),
                KeyCode::PageDown => state.offset.set(state.offset.get().saturating_add(10)),
                _ => {}
            }
            return;
        }
        if self.git_shortcut_key(key.code) {
            return;
        }
        let state = &mut self.workbench.as_mut().expect("workbench").git;
        if state.loading || state.failed {
            return;
        }
        match key.code {
            KeyCode::Up | KeyCode::Char('k') => state.selection = state.selection.saturating_sub(1),
            KeyCode::Down | KeyCode::Char('j') => {
                state.selection = (state.selection + 1).min(state.len().saturating_sub(1))
            }
            KeyCode::Enter => self.git_select(),
            _ => {}
        }
    }

    fn git_escape(&mut self) {
        let state = &mut self.workbench.as_mut().expect("workbench").git;
        state.request.clear();
        state.loading = false;
        state.failed = false;
        match state.page {
            GitPage::Files => self.dismiss_workbench(),
            GitPage::Categories | GitPage::Branches | GitPage::History | GitPage::Repositories => {
                let repo = state.repository.clone();
                state.page = GitPage::Files;
                state.selection = 0;
                self.git_query(GitReadQuery::Snapshot, json!({"repositoryId": repo}));
            }
            GitPage::Detail => {
                state.page = state.detail_back;
                state.offset.set(0);
                self.refresh_dsh_changes();
            }
        }
    }

    fn git_shortcut_key(&mut self, code: KeyCode) -> bool {
        if self.dsh.is_some() {
            if code == KeyCode::Char('r') {
                self.open_dsh_changes();
                return true;
            }
            return false;
        }
        let state = &mut self.workbench.as_mut().expect("workbench").git;
        let repo = state.repository.clone();
        match code {
            KeyCode::Char('b') => {
                state.page = GitPage::Branches;
                state.selection = 0;
                self.git_query(GitReadQuery::Branches, json!({"repositoryId": repo}));
                true
            }
            KeyCode::Char('h') => {
                if state.page == GitPage::History {
                    state.page = GitPage::Files;
                    state.selection = 0;
                    self.git_query(GitReadQuery::Snapshot, json!({"repositoryId": repo}));
                } else {
                    state.page = GitPage::History;
                    state.selection = 0;
                    self.git_query(
                        GitReadQuery::History,
                        json!({"repositoryId": repo, "scope": "current"}),
                    );
                }
                true
            }
            KeyCode::Char('R') => {
                state.page = GitPage::Repositories;
                state.selection = 0;
                self.git_query(GitReadQuery::Repositories, json!({}));
                true
            }
            KeyCode::Char('r') => {
                self.refresh_git_page();
                true
            }
            _ => false,
        }
    }

    fn refresh_git_page(&mut self) {
        let (page, repo) = {
            let state = &self.workbench.as_ref().expect("workbench").git;
            (state.page, state.repository.clone())
        };
        match page {
            GitPage::Files | GitPage::Categories => {
                self.git_query(GitReadQuery::Snapshot, json!({"repositoryId": repo}))
            }
            GitPage::Branches => {
                self.git_query(GitReadQuery::Branches, json!({"repositoryId": repo}))
            }
            GitPage::History => self.git_query(
                GitReadQuery::History,
                json!({"repositoryId": repo, "scope": "current"}),
            ),
            GitPage::Repositories => self.git_query(GitReadQuery::Repositories, json!({})),
            GitPage::Detail => {}
        }
    }

    fn git_select(&mut self) {
        if self.dsh.is_some() {
            self.open_dsh_change_diff();
            return;
        }
        let docked = self.workbench_docked();
        let saved = self.conversation_scroll_from_bottom;
        let state = &mut self.workbench.as_mut().expect("workbench").git;
        match state.page {
            GitPage::Repositories => {
                let Some(row) = state.rows.get(state.selection) else {
                    return;
                };
                state.repository.clone_from(&row.id);
                state.page = GitPage::Files;
                state.selection = 0;
                let params = json!({"repositoryId": state.repository});
                self.git_query(GitReadQuery::Snapshot, params);
            }
            GitPage::Categories if state.selection < 2 => {
                let staged = state.selection == 0;
                state.rows = files_for_side(&state.files, staged);
                state.page = GitPage::Files;
                state.selection = 0;
            }
            GitPage::Categories => {
                state.page = GitPage::History;
                state.selection = 0;
                let params = json!({"repositoryId": state.repository, "scope": "current"});
                self.git_query(GitReadQuery::History, params);
            }
            GitPage::Branches => {
                let Some(row) = state.rows.get(state.selection) else {
                    return;
                };
                if row.current {
                    let repo = state.repository.clone();
                    state.page = GitPage::Files;
                    state.selection = 0;
                    self.git_query(GitReadQuery::Snapshot, json!({"repositoryId": repo}));
                } else {
                    let branch = row.id.clone();
                    self.git_switch_branch(branch);
                }
            }
            GitPage::Files => {
                let Some(row) = state.rows.get(state.selection) else {
                    return;
                };
                let params =
                    json!({"repositoryId": state.repository, "path": row.id, "staged": row.staged});
                state.page = GitPage::Detail;
                state.detail_back = GitPage::Files;
                state.offset.set(0);
                self.git_query(GitReadQuery::Diff, params);
            }
            GitPage::History => {
                if let Some(row) = state.rows.get(state.selection) {
                    let title = row.label.clone();
                    let body = format!("{}\n\n{}", row.label, row.id);
                    if docked {
                        self.layout.viewer =
                            Some(block_viewer::Viewer::open_titled(title, body, saved));
                    } else {
                        state.detail = body;
                        state.detail_back = GitPage::History;
                        state.page = GitPage::Detail;
                        state.offset.set(0);
                    }
                }
            }
            GitPage::Detail => {}
        }
    }

    pub(super) fn git_lines(
        &self,
        view: &Workbench,
        width: usize,
        visible: usize,
    ) -> Vec<Line<'static>> {
        let state = &view.git;
        if state.loading {
            return vec![Line::from(self.locale.text("tui.workbench_loading"))];
        }
        if state.failed {
            return vec![Line::from(self.locale.text("tui.workbench_unavailable"))];
        }
        if state.page == GitPage::Detail {
            let path = state
                .rows
                .get(state.selection)
                .filter(|_| state.detail_back == GitPage::Files)
                .map_or("", |row| row.id.as_str());
            let lines =
                crate::tui::diff::render_unified_diff(&state.detail, width, self.locale, path);
            let start = workbench_page_start(&state.offset, lines.len(), visible.max(1));
            return lines.into_iter().skip(start).take(visible).collect();
        }
        let mut out = Vec::new();
        if state.has_header_row() {
            out.push(git_header_line(state, width, self.locale));
        }
        let list_visible = visible.saturating_sub(out.len()).max(1);
        let labels: Vec<String> = if state.page == GitPage::Categories {
            ["tui.git_staged", "tui.git_unstaged", "tui.git_history"]
                .iter()
                .map(|key| self.locale.text(key).to_owned())
                .collect()
        } else {
            state.rows.iter().map(|row| row.label.clone()).collect()
        };
        if labels.is_empty() {
            let empty_key = if state.page == GitPage::Files {
                "tui.git_clean"
            } else {
                "tui.workbench_empty"
            };
            out.push(Line::styled(
                format!(" {}", self.locale.text(empty_key)),
                theme::style(theme::Role::Dim),
            ));
            return out;
        }
        let start = state
            .selection
            .saturating_add(1)
            .saturating_sub(list_visible);
        out.extend(
            labels
                .into_iter()
                .enumerate()
                .skip(start)
                .take(list_visible)
                .map(|(i, label)| {
                    let row = state.rows.get(i);
                    popup::selectable_line(
                        git_row_spans(
                            &label,
                            state.page,
                            row.is_some_and(|r| r.staged),
                            row.is_some_and(|r| r.current),
                            width.saturating_sub(1),
                        ),
                        i == state.selection,
                    )
                }),
        );
        out
    }
}

impl App {
    pub(in crate::tui) fn refresh_dsh_changes(&mut self) {
        let Some(dsh) = self.dsh.as_ref() else { return };
        if self.workbench.as_ref().is_some_and(|view| {
            view.view == View::Git
                && view.git.page == GitPage::Files
                && (view.git.dsh_seq != dsh.change_seq || view.git.dsh_generation != dsh.generation)
        }) {
            self.open_dsh_changes();
        }
    }

    pub(in crate::tui) fn reset_dsh_changes(&mut self) {
        if let Some(view) = self
            .workbench
            .as_mut()
            .filter(|view| view.view == View::Git)
        {
            view.git = GitState::default();
        }
    }

    fn open_dsh_changes(&mut self) {
        use crate::dsh::changes::Query;
        let Some(dsh) = self.dsh.as_ref() else { return };
        let Some(view) = self.workbench.as_mut() else {
            return;
        };
        view.view = View::Git;
        let seq = dsh.change_seq;
        let mut state = GitState {
            dsh_seq: seq,
            dsh_generation: dsh.generation,
            page: GitPage::Files,
            ..Default::default()
        };
        if let Some(seq) = seq {
            state.request = uuid::Uuid::new_v4().to_string();
            state.loading = true;
            dsh.request_changes(state.request.clone(), Query::Summary { seq });
        }
        view.git = state;
    }

    fn open_dsh_change_diff(&mut self) {
        use crate::dsh::changes::Query;
        let Some(dsh) = self.dsh.as_ref() else { return };
        let state = &mut self.workbench.as_mut().expect("change workbench").git;
        let Some(seq) = state.dsh_seq else { return };
        if state.selection >= state.rows.len() {
            return;
        }
        state.request = uuid::Uuid::new_v4().to_string();
        state.loading = true;
        state.page = GitPage::Detail;
        state.detail_back = GitPage::Files;
        state.offset.set(0);
        dsh.request_changes(
            state.request.clone(),
            Query::Diff {
                seq,
                index: state.selection,
            },
        );
    }

    pub(in crate::tui) fn dsh_changes_loaded(
        &mut self,
        session: &str,
        generation: u64,
        request: &str,
        result: Result<crate::dsh::changes::Reply, crate::dsh::client::DshApiError>,
    ) {
        use crate::dsh::changes::Reply;
        if !self.dsh.as_ref().is_some_and(|dsh| {
            dsh.current_session() == Some(session) && dsh.generation == generation
        }) {
            return;
        }
        let Some(view) = self
            .workbench
            .as_mut()
            .filter(|view| view.view == View::Git && view.git.request == request)
        else {
            return;
        };
        let state = &mut view.git;
        state.loading = false;
        match result {
            Ok(Reply::Summary(summary)) => {
                state.rows = summary
                    .files
                    .into_iter()
                    .map(|file| GitRow {
                        label: format!("{}  +{} −{}", file.display, file.added, file.deleted),
                        id: file.display,
                        staged: false,
                        current: false,
                    })
                    .collect();
            }
            Ok(Reply::Diff(diff)) => state.detail = diff,
            Ok(Reply::Binary | Reply::Oversized) => {
                state.detail = self.locale.text("tui.git_diff_unavailable").into()
            }
            Err(error) if error.code == "http-404" => {
                state.failed = true;
                self.flash_message(UiMessage::new("tui.dsh_changes_expired"));
            }
            Err(error) => {
                state.failed = true;
                self.flash_status(error.to_string());
            }
        }
    }
}

fn git_header_line(state: &GitState, width: usize, locale: LocaleContext) -> Line<'static> {
    let p = theme::current();
    let branch = if state.branch.is_empty() {
        state.project_name.as_str()
    } else {
        state.branch.as_str()
    };
    let tail = match state.page {
        GitPage::Files => format!(" · {}", state.rows.len()),
        GitPage::Branches => format!(" · {}", locale.text("tui.git_branches")),
        GitPage::History => format!(" · {}", locale.text("tui.git_history")),
        GitPage::Repositories => format!(" · {}", locale.text("tui.git_repositories")),
        _ => String::new(),
    };
    let text = truncate_display_width(
        &format!(" {} {branch}{tail}", glyphs::choose("⎇", "*")),
        width,
    );
    Line::from(Span::styled(text, Style::default().fg(p.text_secondary)))
}

fn git_row_spans(
    label: &str,
    page: GitPage,
    staged: bool,
    current: bool,
    width: usize,
) -> Vec<Span<'static>> {
    let palette = theme::current();
    if page == GitPage::Branches {
        let dot = if current {
            Span::styled(
                format!(" {} ", glyphs::choose("●", "*")),
                Style::default().fg(palette.accent_success),
            )
        } else {
            Span::styled("   ", palette.dim())
        };
        let room = width.saturating_sub(3);
        let style = if current {
            Style::default()
                .fg(palette.text_primary)
                .add_modifier(Modifier::BOLD)
        } else {
            palette.muted()
        };
        return vec![
            dot,
            Span::styled(truncate_display_width(label, room), style),
        ];
    }
    if let Some((prefix, value)) = label.split_once(" · ") {
        let styles = match page {
            GitPage::Files => Some((
                if staged {
                    theme::style(theme::Role::Success)
                } else if prefix == "?" {
                    palette.dim()
                } else {
                    theme::style(theme::Role::Warning)
                },
                Style::default().fg(palette.path),
            )),
            GitPage::History => Some((palette.dim(), Style::default())),
            _ => None,
        };
        if let Some((prefix_style, value_style)) = styles {
            let lead = format!(" {prefix} ");
            let room = width.saturating_sub(lead.width());
            let shown = if page == GitPage::Files {
                truncate_path_tail(value, room)
            } else {
                truncate_display_width(value, room)
            };
            return vec![
                Span::styled(lead, prefix_style),
                Span::styled(shown, value_style),
            ];
        }
    }
    vec![Span::styled(
        format!(
            " {}",
            truncate_display_width(label, width.saturating_sub(1))
        ),
        palette.muted(),
    )]
}

/// 窄栏展示文件路径时保留尾部文件名，超宽截去前端目录并冠以省略号。
fn truncate_path_tail(path: &str, max_width: usize) -> String {
    if path.width() <= max_width {
        return path.to_owned();
    }
    if max_width <= 1 {
        return truncate_display_width(path, max_width);
    }
    let mut kept = Vec::new();
    let mut used = 1usize; // 给前缀 `…` 留 1 列
    for ch in path.chars().rev() {
        let w = unicode_width::UnicodeWidthChar::width(ch).unwrap_or(0);
        if used + w > max_width {
            break;
        }
        kept.push(ch);
        used += w;
    }
    kept.reverse();
    let tail: String = kept.into_iter().collect();
    format!("…{tail}")
}

impl GitState {
    pub(super) fn scroll(&mut self, delta: isize) {
        if self.detail() {
            self.offset
                .set(self.offset.get().saturating_add_signed(delta));
        } else if !self.loading && !self.failed {
            self.selection = super::scroll_row(self.selection, self.len(), delta);
        }
    }

    fn len(&self) -> usize {
        if self.page == GitPage::Categories {
            3
        } else {
            self.rows.len()
        }
    }
    fn apply_reply(&mut self, value: Value, unavailable: &str) {
        match self.page {
            GitPage::Repositories => self.apply_repositories_reply(&value),
            GitPage::Categories => {
                if let Some(branch) = value["branch"].as_str() {
                    self.branch = branch.to_owned();
                }
                self.files = value["files"].as_array().cloned().unwrap_or_default();
            }
            GitPage::Files => {
                if let Some(branch) = value["branch"].as_str() {
                    self.branch = branch.to_owned();
                }
                self.files = value["files"].as_array().cloned().unwrap_or_default();
                self.rows = all_change_rows(&self.files);
                self.selection = self.selection.min(self.rows.len().saturating_sub(1));
            }
            GitPage::Branches => self.apply_branches_reply(&value),
            GitPage::History => self.apply_history_reply(&value),
            GitPage::Detail => {
                self.detail = if value["binary"] == true || !value["unsupported"].is_null() {
                    unavailable.into()
                } else if let Some(patch) = value["patch"].as_str() {
                    patch.into()
                } else {
                    format!(
                        "{}\n{}\n\n{}\n{}",
                        value["leftLabel"].as_str().unwrap_or(""),
                        value["left"].as_str().unwrap_or(""),
                        value["rightLabel"].as_str().unwrap_or(""),
                        value["right"].as_str().unwrap_or("")
                    )
                };
            }
        }
    }

    fn apply_repositories_reply(&mut self, value: &Value) {
        self.rows = value["repositories"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|v| v["available"] == true)
            .filter_map(|v| {
                let id = v["id"].as_str()?;
                let name = v["path"]
                    .as_str()
                    .filter(|path| !path.is_empty())
                    .unwrap_or(&self.project_name);
                let branch = v["branch"].as_str().unwrap_or("");
                let label = if branch.is_empty() {
                    name.to_owned()
                } else {
                    format!("{name} ({branch})")
                };
                Some(GitRow {
                    id: id.into(),
                    label,
                    staged: false,
                    current: id == self.repository,
                })
            })
            .collect();
    }

    fn apply_branches_reply(&mut self, value: &Value) {
        let mut rows: Vec<GitRow> = value["branches"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|v| {
                let name = v["name"].as_str()?;
                Some(GitRow {
                    id: name.into(),
                    label: name.into(),
                    staged: false,
                    current: v["current"] == true,
                })
            })
            .collect();
        // 当前分支置顶，其余按主分支（main/master）优先排序。
        rows.sort_by_key(|row| {
            (
                !row.current,
                !matches!(row.id.as_str(), "main" | "master"),
                row.id.clone(),
            )
        });
        self.rows = rows;
        self.selection = 0;
    }

    fn apply_history_reply(&mut self, value: &Value) {
        self.rows = value["commits"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|v| {
                Some(GitRow {
                    id: v["id"].as_str()?.into(),
                    label: format!(
                        "{} · {}",
                        v["date"].as_str().unwrap_or(""),
                        v["subject"].as_str().unwrap_or("")
                    ),
                    staged: false,
                    current: false,
                })
            })
            .collect();
    }
}

/// 后台执行分支切换并拉回最新快照（Native RPC 与 Standalone 同构，有界轮询防悬挂）。
fn run_branch_switch(
    native: Option<(crate::host::HostClient, u64, u64)>,
    dev: Option<std::sync::Arc<clat_core::client_ports::development::DevelopmentService>>,
    repository: &str,
    branch: &str,
) -> Result<Value, String> {
    let op_id = uuid::Uuid::new_v4().to_string();
    let start_params = json!({
        "repositoryId": repository,
        "operationId": op_id,
        "action": "branch.switch",
        "branch": branch,
    });
    let call = |method: &str, params: Value| -> Result<Value, String> {
        if let Some((client, _, _)) = &native {
            client.call(method, &params)
        } else if let Some(service) = &dev {
            service.request(method, params, None)
        } else {
            Err("git_unavailable".into())
        }
    };
    let mut view = call("git.start", start_params)?;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while matches!(view["phase"].as_str(), Some("pending" | "running"))
        && std::time::Instant::now() < deadline
    {
        std::thread::sleep(std::time::Duration::from_millis(30));
        view = call(
            "git.operation",
            json!({"repositoryId": repository, "operationId": op_id}),
        )?;
    }
    let switch_err = if view["phase"].as_str() != Some("completed") {
        Some(
            view["error"]
                .as_str()
                .or_else(|| view["phase"].as_str())
                .unwrap_or("failed")
                .to_owned(),
        )
    } else {
        None
    };
    let mut snapshot = call("git.snapshot", json!({"repositoryId": repository}))?;
    if let (Some(err), Some(map)) = (switch_err, snapshot.as_object_mut()) {
        map.insert("switchError".into(), json!(err));
    }
    Ok(snapshot)
}

/// 同屏合并展示已暂存与未暂存变更（已暂存标 `S`，未暂存保留原状态字母），避免多级分类套娃。
fn all_change_rows(files: &[Value]) -> Vec<GitRow> {
    let mut out = files_for_side(files, true);
    for row in &mut out {
        row.label = format!("S · {}", row.id);
    }
    out.extend(files_for_side(files, false));
    out
}

fn files_for_side(files: &[Value], staged: bool) -> Vec<GitRow> {
    files
        .iter()
        .filter(|file| {
            if staged {
                file["staged"] == true
            } else {
                file["unstaged"] == true || file["untracked"] == true
            }
        })
        .filter_map(|file| {
            let path = file["path"].as_str()?;
            let status = if file["untracked"] == true && !staged {
                "?"
            } else {
                file["status"].as_str().unwrap_or("M")
            };
            Some(GitRow {
                label: format!("{status} · {path}"),
                id: path.into(),
                staged,
                current: false,
            })
        })
        .collect()
}

#[cfg(all(test, feature = "runtime-tests"))]
mod tests {
    use super::*;
    use crate::tui::snapshot_tests::Harness;

    #[test]
    fn dsh_changes_refresh_list_without_replacing_open_diff() {
        let mut app = App::open_dsh(0).expect("DSH test shell");
        let (requests, _request_rx) = std::sync::mpsc::channel();
        let (events, _event_rx) = crate::dsh::backend::event_channel();
        app.dsh = Some(crate::tui::dsh_events::DshState::new(
            0,
            json!({}),
            requests,
            events,
        ));
        app.workbench = Some(Workbench {
            view: View::Git,
            git: GitState {
                page: GitPage::Detail,
                detail: "previous diff".into(),
                ..Default::default()
            },
            ..Default::default()
        });
        app.dsh.as_mut().unwrap().change_seq = Some(7);
        app.refresh_dsh_changes();
        let git = &app.workbench.as_ref().unwrap().git;
        assert_eq!(git.detail, "previous diff");
        assert_eq!(git.page, GitPage::Detail);

        app.git_escape();
        let git = &app.workbench.as_ref().unwrap().git;
        assert_eq!(git.page, GitPage::Files);
        assert_eq!(git.dsh_seq, Some(7));

        app.dsh.as_mut().unwrap().change_seq = Some(10);
        app.refresh_dsh_changes();
        let git = &app.workbench.as_ref().unwrap().git;
        assert_eq!(git.dsh_seq, Some(10));

        app.dsh.as_mut().unwrap().generation += 1;
        app.refresh_dsh_changes();
        assert_eq!(app.workbench.as_ref().unwrap().git.dsh_generation, 1);
    }

    #[test]
    fn git_old_repository_reply_cannot_replace_new_selection() {
        let mut harness = Harness::trusted("git-reply-scope", 80, 24);
        let app = &mut harness.app;
        let session = app.session_id.clone();
        let project = app.project.root().to_path_buf();
        let workbench = Workbench {
            view: View::Git,
            git: GitState {
                page: GitPage::Categories,
                repository: "second".into(),
                request: "new-request".into(),
                loading: true,
                ..GitState::default()
            },
            ..Workbench::default()
        };
        app.workbench = Some(workbench);
        app.workbench_git_reply(
            "old-request",
            None,
            session.clone(),
            &project,
            Ok(json!({"files":[{"path":"old"}]})),
        );
        assert!(app.workbench.as_ref().unwrap().git.loading);
        assert!(app.workbench.as_ref().unwrap().git.files.is_empty());
        app.workbench_git_reply(
            "new-request",
            None,
            session.clone(),
            &project.join("other"),
            Ok(json!({"files":[{"path":"wrong-project"}]})),
        );
        assert!(app.workbench.as_ref().unwrap().git.files.is_empty());
        app.workbench_git_reply(
            "new-request",
            None,
            session,
            &project,
            Ok(json!({"files":[{"path":"new"}]})),
        );
        assert_eq!(app.workbench.as_ref().unwrap().git.files[0]["path"], "new");
    }

    #[test]
    fn staged_and_unstaged_lists_preserve_shared_files() {
        let files = vec![
            json!({"path":"both", "staged":true, "unstaged":true}),
            json!({"path":"new", "untracked":true}),
        ];
        assert_eq!(files_for_side(&files, true).len(), 1);
        assert_eq!(files_for_side(&files, false).len(), 2);
    }

    #[test]
    fn git_workbench_untracked_file_detail_renders_added_lines_with_numbers() {
        let mut harness = Harness::trusted("git-untracked-diff", 80, 24);
        let app = &mut harness.app;
        let session = app.session_id.clone();
        let project = app.project.root().to_path_buf();
        app.workbench = Some(Workbench {
            view: View::Git,
            git: GitState {
                page: GitPage::Detail,
                repository: "repo".into(),
                request: "untracked-req".into(),
                loading: true,
                ..GitState::default()
            },
            ..Workbench::default()
        });
        // 镜像 src/development/git/query.rs::working_patch(untracked = true) 的真实输出格式。
        app.workbench_git_reply(
            "untracked-req",
            None,
            session,
            &project,
            Ok(json!({"patch": "+first line\n+second line\n"})),
        );
        let view = app.workbench.as_ref().expect("workbench open");
        let rendered = app.git_lines(
            view,
            DialogSize::Detail.inner_width(Rect::new(0, 0, 80, 24)),
            10,
        );
        assert_eq!(rendered.len(), 2);
        assert!(
            rendered[0].to_string().starts_with("    1 +first line"),
            "first untracked line must render as numbered addition: {:?}",
            rendered[0].to_string()
        );
        assert!(
            rendered[1].to_string().starts_with("    2 +second line"),
            "second untracked line must render as numbered addition: {:?}",
            rendered[1].to_string()
        );
        assert_eq!(
            rendered[0].spans[1].style,
            crate::tui::theme::style(crate::tui::theme::Role::DiffAdded)
        );
        assert_eq!(
            rendered[1].spans[1].style,
            crate::tui::theme::style(crate::tui::theme::Role::DiffAdded)
        );
    }

    #[test]
    fn docked_git_diff_opens_fullscreen_viewer_and_returns_to_files() {
        let mut harness = Harness::trusted("docked-git-diff-viewer", 160, 28);
        harness.draw_projection();
        let app = &mut harness.app;
        let session = app.session_id.clone();
        let project = app.project.root().to_path_buf();
        app.workbench = Some(Workbench {
            view: View::Git,
            git: GitState {
                page: GitPage::Detail,
                detail_back: GitPage::Files,
                request: "diff-req".into(),
                loading: true,
                rows: vec![GitRow {
                    label: "M · src/tui/dock.rs".into(),
                    id: "src/tui/dock.rs".into(),
                    staged: false,
                    current: false,
                }],
                selection: 0,
                ..Default::default()
            },
            ..Default::default()
        });
        assert!(app.workbench_docked());
        app.workbench_git_reply(
            "diff-req",
            None,
            session,
            &project,
            Ok(json!({
                "patch": "@@ -1,2 +1,2 @@\n-let old = 1;\n+let new = 2;\n"
            })),
        );
        // 停靠态自动转入全屏 BlockViewer 精读 Diff，边栏留在文件列表。
        assert!(app.layout.viewer.is_some());
        assert_eq!(app.workbench.as_ref().unwrap().git.page, GitPage::Files);
        // 按 Esc 关掉全屏查看器后直接回到原文件列表，无需再多按一步返回。
        harness.key(KeyCode::Esc);
        assert!(harness.app.layout.viewer.is_none());
        assert_eq!(
            harness.app.workbench.as_ref().unwrap().git.page,
            GitPage::Files
        );
        assert!(harness.app.workbench_docked());
    }

    #[test]
    fn git_tab_opens_directly_on_project_files_and_supports_branch_list() {
        let mut harness = Harness::trusted("git-direct-files-and-branches", 160, 28);
        harness.draw_projection();
        harness.app.select_workbench_tab(4);
        let view = harness.app.workbench.as_ref().unwrap();
        assert_eq!(view.git.page, GitPage::Files);
        assert_eq!(view.git.repository, "project");
        let req = view.git.request.clone();
        let session = harness.app.session_id.clone();
        let project = harness.app.project.root().to_path_buf();
        harness.app.workbench_git_reply(
            &req,
            None,
            session.clone(),
            &project,
            Ok(json!({
                "branch": "main",
                "files": [
                    {"path": "src/a.rs", "status": "M", "staged": true, "unstaged": false},
                    {"path": "src/b.rs", "status": "M", "staged": false, "unstaged": true}
                ]
            })),
        );
        let view = harness.app.workbench.as_ref().unwrap();
        assert_eq!(view.git.branch, "main");
        assert_eq!(view.git.rows.len(), 2);
        assert_eq!(harness.app.layout.branch.as_deref(), Some("main"));

        // 按 `b` 进入分支切换列表，当前分支置顶。
        harness.key(KeyCode::Char('b'));
        let req = harness.app.workbench.as_ref().unwrap().git.request.clone();
        assert_eq!(
            harness.app.workbench.as_ref().unwrap().git.page,
            GitPage::Branches
        );
        harness.app.workbench_git_reply(
            &req,
            None,
            session,
            &project,
            Ok(json!({
                "branches": [
                    {"name": "feature/x", "current": false},
                    {"name": "main", "current": true}
                ]
            })),
        );
        let rows = &harness.app.workbench.as_ref().unwrap().git.rows;
        assert_eq!(rows[0].id, "main");
        assert!(rows[0].current);
        assert_eq!(rows[1].id, "feature/x");
    }
}

impl GitState {
    pub(super) fn detail(&self) -> bool {
        self.page == GitPage::Detail
    }
}
