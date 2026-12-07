//! `@` 项目文件模糊补全（TUI-OC-08）。
//!
//! 仅在光标紧邻无空格 `@<prefix>` token 且不冲突整行 `@ <image>` 附件命令时触发；
//! Standalone 复用 `FileBrowser::search`，Attached 异步复用 Host `"files.search"` RPC，
//! DSH 通过宿主 fileReferences 目录补全。选中后仅局部替换当前 `@token`，
//! 并按会话级 frecency 加权排序。

use std::collections::HashMap;

use super::*;
use crate::tui::command_palette::fuzzy_score;

const MAX_VISIBLE_FILES: usize = 8;

#[cfg(test)]
#[test]
fn dsh_reference_completion_handles_quotes_and_directory_descent() {
    let draft = "read @\"my folder/do notes";
    let (start, end, query, _) = active_dsh_mention(draft, draft.len()).unwrap();
    assert_eq!(
        (start, end, query.as_str()),
        (5, draft.len(), "my folder/do notes")
    );
    assert_eq!(
        format_dsh_reference("my folder/docs/", false, true),
        "@\"my folder/docs/"
    );
    assert_eq!(
        format_dsh_reference("my folder/docs/note.md", true, false),
        "@\"my folder/docs/note.md\" "
    );
    assert!(active_dsh_mention("mail me@host", 12).is_none());
}

#[derive(Default)]
pub(in crate::tui) struct FilePickerUi {
    pub(super) open: bool,
    pub(super) query: String,
    pub(super) token_start: usize,
    pub(super) token_end: usize,
    pub(super) line_suffix: String,
    pub(super) dsh_quoted: bool,
    pub(super) candidates: Vec<String>,
    pub(super) dsh_sessions: Vec<crate::dsh::references::SessionReference>,
    pub(super) selected: usize,
    pub(super) request_seq: u64,
    pub(super) loading: bool,
    search_error: Option<UiMessage>,
    frecency: HashMap<String, (u32, u64)>,
    frecency_tick: u64,
}

impl FilePickerUi {
    pub(super) fn close(&mut self) {
        self.open = false;
        self.candidates.clear();
        self.dsh_sessions.clear();
        self.selected = 0;
        self.loading = false;
        self.search_error = None;
    }

    fn len(&self) -> usize {
        self.candidates.len() + self.dsh_sessions.len()
    }

    fn dsh_session(&self, index: usize) -> Option<&crate::dsh::references::SessionReference> {
        index
            .checked_sub(self.candidates.len())
            .and_then(|index| self.dsh_sessions.get(index))
    }

    pub(super) fn record_pick(&mut self, path: &str) {
        self.frecency_tick = self.frecency_tick.saturating_add(1);
        let tick = self.frecency_tick;
        let entry = self.frecency.entry(path.to_owned()).or_insert((0, tick));
        entry.0 = entry.0.saturating_add(1);
        entry.1 = tick;
    }

    fn frecency_bonus(&self, path: &str) -> i32 {
        let Some(&(count, last_tick)) = self.frecency.get(path) else {
            return 0;
        };
        let recency = if self.frecency_tick.saturating_sub(last_tick) <= 5 {
            40
        } else {
            15
        };
        (count.min(10) as i32) * 18 + recency
    }

    pub(super) fn apply_ranked_paths(&mut self, paths: Vec<String>, query: &str) {
        let mut scored: Vec<(i32, String)> = paths
            .into_iter()
            .filter_map(|path| {
                let base = fuzzy_score(&path, query)?;
                let bonus = self.frecency_bonus(&path);
                Some((base + bonus, path))
            })
            .collect();
        // Preserve the project browser's order for equally ranked completions.
        scored.sort_by_key(|(score, _)| std::cmp::Reverse(*score));
        self.candidates = scored.into_iter().map(|(_, p)| p).collect();
        if self.selected >= self.candidates.len() {
            self.selected = 0;
        }
    }
}

/// 识别光标紧邻的活跃 `@<path_query>[#line_suffix]` token；
/// 排除邮箱地址（如 `user@example.com`）和整行图片附件语法（`@ <path>`）。
pub(super) fn active_at_mention(
    text: &str,
    cursor: usize,
) -> Option<(usize, usize, String, String)> {
    let prefix = text.get(..cursor)?;
    let token_start = prefix
        .rfind(|ch: char| ch.is_whitespace())
        .map_or(0, |idx| {
            idx + prefix[idx..].chars().next().map_or(0, char::len_utf8)
        });
    let token = &prefix[token_start..];
    let body = token.strip_prefix('@')?;
    if body.contains(char::is_whitespace) {
        return None;
    }
    let end = cursor
        + text[cursor..]
            .find(char::is_whitespace)
            .unwrap_or(text.len() - cursor);
    let path_query = body.split('#').next().unwrap_or_default();
    let line_suffix = text[token_start..end]
        .find('#')
        .map_or("", |pos| &text[token_start + pos..end]);
    Some((
        token_start,
        end,
        path_query.to_owned(),
        line_suffix.to_owned(),
    ))
}

fn active_dsh_mention(text: &str, cursor: usize) -> Option<(usize, usize, String, String)> {
    let prefix = text.get(..cursor)?;
    let (line_start, line) = prefix
        .rsplit_once('\n')
        .map_or((0, prefix), |(previous, line)| (previous.len() + 1, line));
    if let Some(at) = line.rfind("@\"")
        && line[..at]
            .chars()
            .next_back()
            .is_none_or(char::is_whitespace)
        && !line[at + 2..].contains('"')
    {
        let rest = text[cursor..].split('\n').next().unwrap_or_default();
        let end = rest.find('"').map_or(cursor, |quote| cursor + quote + 1);
        return Some((
            line_start + at,
            end,
            line[at + 2..].to_owned(),
            String::new(),
        ));
    }
    let (start, end, _, _) = active_at_mention(text, cursor)?;
    let query = &text[start + 1..cursor];
    if query.contains('"') {
        return None;
    }
    Some((start, end, query.to_owned(), String::new()))
}

fn format_dsh_reference(path: &str, preserve_quote: bool, drill: bool) -> String {
    let quoted = preserve_quote || path.contains(char::is_whitespace);
    if drill {
        return if quoted {
            format!("@\"{path}")
        } else {
            format!("@{path}")
        };
    }
    if quoted {
        format!("@\"{path}\" ")
    } else {
        format!("@{path} ")
    }
}

impl App {
    pub(super) fn update_file_picker(&mut self) {
        if self.dsh.as_ref().is_some_and(|dsh| !dsh.is_typert())
            || self.discovery.picker.is_some()
            || self.discovery_modal_open()
            || self.workbench_has_key_focus()
            || self.loading.is_some()
        {
            self.p1.file_picker.close();
            return;
        }
        let Some((token_start, token_end, query, line_suffix)) = self.active_file_token() else {
            self.p1.file_picker.close();
            return;
        };
        let quoted = self.dsh.is_some() && self.input.text()[token_start..].starts_with("@\"");
        let query_changed = !self.p1.file_picker.open
            || self.p1.file_picker.query != query
            || self.p1.file_picker.dsh_quoted != quoted;
        self.p1.file_picker.open = true;
        self.p1.file_picker.token_start = token_start;
        self.p1.file_picker.token_end = token_end;
        self.p1.file_picker.line_suffix = line_suffix;
        self.p1.file_picker.dsh_quoted = quoted;
        if !query_changed {
            return;
        }
        self.p1.file_picker.query = query.clone();
        self.p1.file_picker.selected = 0;
        // 查询变更时立即停用旧候选，防止异步回包前误插上一轮路径（P2 · OC-08）。
        self.p1.file_picker.candidates.clear();
        self.p1.file_picker.dsh_sessions.clear();
        self.p1.file_picker.loading = false;
        self.p1.file_picker.search_error = None;
        self.p1.file_picker.request_seq = self.p1.file_picker.request_seq.wrapping_add(1);
        let seq = self.p1.file_picker.request_seq;
        if self.dsh.is_some() {
            self.request_dsh_file_references();
        } else if let Some(app) = &self.application {
            let result = app.file_browser().search(&query).and_then(extract_paths);
            self.apply_file_search_results(seq, result);
        } else if let (Some(native), Some(ui)) = (&self.native, self.event_sender.clone())
            && native.online
        {
            self.p1.file_picker.loading = true;
            let client = native.client.clone();
            thread::spawn(move || {
                // Older Hosts reject an explicitly empty query and accept an omitted one.
                let params = if query.is_empty() {
                    serde_json::json!({})
                } else {
                    serde_json::json!({"query": query})
                };
                let result = client.call("files.search", &params).and_then(extract_paths);
                let _ = ui.send(UiEvent::FileSearchLoaded { seq, result });
            });
        } else {
            self.p1.file_picker.search_error = Some(UiMessage::new(if self.native.is_some() {
                "tui.host_offline"
            } else {
                "tui.project_application_is_unavailable"
            }));
        }
    }

    pub(super) fn apply_file_search_results(
        &mut self,
        seq: u64,
        result: Result<Vec<String>, String>,
    ) {
        let picker = &mut self.p1.file_picker;
        if !picker.open || picker.request_seq != seq {
            return;
        }
        picker.loading = false;
        picker.search_error = None;
        match result {
            Ok(paths) => {
                let query = picker.query.clone();
                picker.apply_ranked_paths(paths, &query);
            }
            Err(error) => {
                picker.search_error = Some(UiMessage::new("tui.file_picker_search_failed").arg(
                    "error",
                    error.split_whitespace().collect::<Vec<_>>().join(" "),
                ));
            }
        }
    }

    pub(super) fn handle_file_picker_key(&mut self, key: KeyEvent) -> bool {
        if !self.p1.file_picker.open {
            return false;
        }
        let len = self.p1.file_picker.len();
        match key.code {
            KeyCode::Esc => {
                self.p1.file_picker.close();
                true
            }
            KeyCode::Up => {
                self.p1.file_picker.selected = self.p1.file_picker.selected.saturating_sub(1);
                true
            }
            KeyCode::Down => {
                if len > 0 {
                    self.p1.file_picker.selected = (self.p1.file_picker.selected + 1).min(len - 1);
                }
                true
            }
            // 补全打开期间始终消费 Tab/Enter，避免加载中或空候选时误触普通提交或插话。
            KeyCode::Tab | KeyCode::Enter => {
                if !self.file_picker_token_is_current() {
                    self.update_file_picker();
                    return true;
                }
                if let Some(path) = self.file_picker_selection().map(str::to_owned) {
                    let is_session = self
                        .p1
                        .file_picker
                        .dsh_session(self.p1.file_picker.selected)
                        .is_some();
                    let start = self.p1.file_picker.token_start;
                    let end = self.p1.file_picker.token_end;
                    let suffix = self.p1.file_picker.line_suffix.clone();
                    self.p1.file_picker.record_pick(&path);
                    self.p1.file_picker.close();
                    let dsh = self.dsh.is_some();
                    let drill =
                        dsh && !is_session && key.code == KeyCode::Tab && path.ends_with('/');
                    let quoted = self.input.text()[start..end].starts_with("@\"");
                    let replacement = if is_session {
                        format!("{path} ")
                    } else if dsh {
                        format_dsh_reference(&path, quoted, drill)
                    } else {
                        format!("@{path}{suffix} ")
                    };
                    let replacement = if self.input.text()[end..].starts_with(char::is_whitespace) {
                        replacement.trim_end()
                    } else {
                        &replacement
                    };
                    self.input.replace_range(start, end, replacement);
                    if drill {
                        self.update_file_picker();
                    }
                }
                true
            }
            _ => false,
        }
    }

    fn file_picker_token_is_current(&self) -> bool {
        let picker = &self.p1.file_picker;
        self.active_file_token()
            .is_some_and(|(start, end, query, suffix)| {
                start == picker.token_start
                    && end == picker.token_end
                    && query == picker.query
                    && suffix == picker.line_suffix
            })
    }

    fn active_file_token(&self) -> Option<(usize, usize, String, String)> {
        if self.dsh.is_some() {
            active_dsh_mention(self.input.text(), self.input.cursor())
        } else {
            active_at_mention(self.input.text(), self.input.cursor())
        }
    }

    pub(super) fn file_picker_selection(&self) -> Option<&str> {
        let picker = &self.p1.file_picker;
        if picker.loading || !self.file_picker_token_is_current() {
            return None;
        }
        picker
            .candidates
            .get(picker.selected)
            .map(String::as_str)
            .or_else(|| {
                picker
                    .dsh_session(picker.selected)
                    .map(|row| row.mention.as_str())
            })
    }

    pub(super) fn draw_file_picker(&self, frame: &mut Frame) {
        if !self.p1.file_picker.open || self.input_area.width < 12 || self.input_area.y < 4 {
            return;
        }
        let picker = &self.p1.file_picker;
        let status = if picker.len() == 0 {
            let width = usize::from(self.input_area.width).saturating_sub(4).max(1);
            wrap_text(&picker.status_text(self.locale), width)
        } else {
            Vec::new()
        };
        let rows = picker.len().max(status.len()).clamp(1, MAX_VISIBLE_FILES);
        let rect = above_composer(
            self.input_area,
            frame.area(),
            rows as u16 + 4 + modal_v_pad(),
        );
        if rect.height < 3 {
            return;
        }
        let layout = composer_popup_sections(rect, rows, 1);
        self.layout.modal(rect);
        clear_popup_with_guards(frame, rect);
        frame.render_widget(
            composer_popup_block(self.locale.text(if self.dsh.is_some() {
                "tui.dsh_reference_title"
            } else {
                "tui.file_picker_title"
            })),
            rect,
        );
        let inner = layout.body;

        let mut lines = Vec::new();
        if !status.is_empty() {
            let style = theme::style(if picker.search_error.is_some() {
                theme::Role::Error
            } else {
                theme::Role::Dim
            });
            lines.extend(
                status
                    .into_iter()
                    .take(usize::from(inner.height))
                    .map(|line| Line::styled(format!("  {line}"), style)),
            );
        } else {
            let visible = usize::from(inner.height);
            let scroll = selected_window_start(picker.selected, picker.len(), visible);
            for idx in (scroll..picker.len()).take(visible) {
                let label = picker
                    .candidates
                    .get(idx)
                    .map(String::as_str)
                    .or_else(|| picker.dsh_session(idx).map(|row| row.title()))
                    .unwrap_or_default();
                lines.push(file_choice_row(
                    label,
                    &picker.query,
                    idx == picker.selected,
                    usize::from(inner.width),
                ));
            }
        }
        popup::hover_selectable(&mut lines, inner, &self.layout);
        frame.render_widget(Paragraph::new(lines), inner);
        let footer = self.locale.text("tui.file_picker_footer");
        let footer = if UnicodeWidthStr::width(footer) <= usize::from(layout.footer.width) {
            footer
        } else {
            self.locale.text("tui.esc_close")
        };
        frame.render_widget(popup::shortcut_footer(footer), layout.footer);
    }
}

fn extract_paths(value: serde_json::Value) -> Result<Vec<String>, String> {
    let paths = value["paths"]
        .as_array()
        .ok_or_else(|| "missing paths in file search response".to_owned())?;
    paths
        .iter()
        .map(|path| {
            path.as_str()
                .map(str::to_owned)
                .ok_or_else(|| "invalid file search path".to_owned())
        })
        .collect()
}

impl FilePickerUi {
    fn status_text(&self, locale: LocaleContext) -> String {
        if let Some(error) = &self.search_error {
            return locale.render(error);
        }
        locale
            .text(if self.loading {
                "tui.file_picker_searching"
            } else {
                "tui.file_picker_empty"
            })
            .to_owned()
    }
}

fn file_choice_row(path: &str, query: &str, selected: bool, width: usize) -> Line<'static> {
    let marker = if selected {
        glyphs::prompt_arrow()
    } else {
        "  "
    };
    let path = truncate_display_width(path, width.saturating_sub(marker.width()));
    let mut row = popup::selectable_row(&path, query, selected);
    row.spans[0] = Span::raw(marker);
    if selected {
        row.spans
            .push(Span::raw(" ".repeat(width.saturating_sub(row.width()))));
    }
    row
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn active_at_mention_detects_inline_file_tokens_and_ignores_emails_and_image_alias() {
        assert_eq!(
            active_at_mention("check @src/tui/md#L10-20", "check @src/tui/md#L10-20".len()),
            Some((6, 24, "src/tui/md".into(), "#L10-20".into()))
        );
        assert_eq!(
            active_at_mention("@", 1),
            Some((0, 1, String::new(), String::new()))
        );
        // 整行图片附件语法 `@ path`（带空格）不触发文件补全。
        assert_eq!(active_at_mention("@ /tmp/a.png", 12), None);
        // 邮箱地址不触发文件补全。
        assert_eq!(active_at_mention("mail user@example.com", 21), None);
    }

    #[test]
    fn frecency_boosts_recently_selected_files_above_equal_matches() {
        let mut ui = FilePickerUi::default();
        ui.record_pick("src/b.rs");
        ui.apply_ranked_paths(vec!["src/a.rs".into(), "src/b.rs".into()], "src/");
        assert_eq!(ui.candidates[0], "src/b.rs");
    }

    #[cfg(feature = "runtime-tests")]
    #[test]
    fn file_picker_bare_at_lists_files_and_accepts_one_without_sending() {
        let mut tui = crate::tui::snapshot_tests::Harness::trusted("bare-at", 100, 24);
        std::fs::create_dir_all(tui.project_root.join("a")).unwrap();
        std::fs::write(tui.project_root.join("a/nested.rs"), "").unwrap();
        std::fs::write(tui.project_root.join("z-root.txt"), "").unwrap();
        tui.key(KeyCode::Char('@'));
        assert_eq!(
            tui.app.p1.file_picker.candidates,
            ["z-root.txt", "a/nested.rs"]
        );
        tui.key(KeyCode::Tab);
        assert_eq!(tui.app.input.text(), "@z-root.txt ");
        assert!(!tui.app.running);
    }

    #[cfg(feature = "runtime-tests")]
    #[test]
    fn file_picker_pending_request_does_not_report_no_matches() {
        let mut tui = crate::tui::snapshot_tests::Harness::trusted("at-loading", 100, 24);
        tui.key(KeyCode::Char('@'));
        tui.app.p1.file_picker.candidates.clear();
        tui.app.p1.file_picker.loading = true;
        assert!(
            !tui.draw_projection()
                .contains(tui.app.locale.text("tui.file_picker_empty"))
        );
        let seq = tui.app.p1.file_picker.request_seq;
        tui.app
            .apply_file_search_results(seq.wrapping_sub(1), Err("old request".into()));
        assert!(tui.app.p1.file_picker.loading);
        tui.app
            .apply_file_search_results(seq, Err("fixture connection error".into()));
        let screen = tui.draw_projection();
        assert!(screen.contains("fixture connection error"));
        assert!(!screen.contains(tui.app.locale.text("tui.file_picker_empty")));
    }

    #[cfg(feature = "runtime-tests")]
    #[test]
    fn file_picker_clears_stale_candidates_and_consumes_enter_while_loading_or_empty() {
        let mut harness = crate::tui::snapshot_tests::Harness::trusted("p2-file-picker", 80, 24);
        harness.app.p1.file_picker.open = true;
        harness.app.p1.file_picker.loading = true;
        harness.app.p1.file_picker.candidates.clear();
        harness.app.input.insert_str("@nonexistent_xyz");
        // 加载中按 Enter 必须被补全浮层消费，绝不触发普通提交。
        let consumed = harness
            .app
            .handle_file_picker_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert!(consumed);
        assert!(harness.app.p1.file_picker.open);
        assert_eq!(harness.app.input.text(), "@nonexistent_xyz");
        assert!(!harness.app.running);
    }

    #[cfg(feature = "runtime-tests")]
    #[test]
    fn paste_during_file_completion_retires_old_candidates_before_accepting() {
        let mut harness = crate::tui::snapshot_tests::Harness::trusted("paste-in-mention", 80, 24);
        std::fs::write(harness.project_root.join("apple.txt"), "").unwrap();
        harness.key(KeyCode::Char('@'));
        harness.key(KeyCode::Char('a'));
        assert!(
            harness
                .app
                .p1
                .file_picker
                .candidates
                .iter()
                .any(|p| p == "apple.txt")
        );
        harness.event(UiEvent::Terminal(Event::Paste("zzz".into())));
        harness.key(KeyCode::Enter);
        assert_eq!(harness.app.input.text(), "@azzz");
        assert!(!harness.app.running);
    }
}
