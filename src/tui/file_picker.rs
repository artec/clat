//! `@` 项目文件模糊补全（TUI-OC-08）。
//!
//! 仅在光标紧邻无空格 `@<prefix>` token 且不冲突整行 `@ <image>` 附件命令时触发；
//! Standalone 复用 `FileBrowser::search`，Attached 异步复用 Host `"files.search"` RPC，
//! DSH 静默降级不开启。选中后仅局部替换当前 `@token`（保留同行前后文与 `#L` 尾缀），
//! 并按会话级 frecency 加权排序。

use std::collections::HashMap;

use super::*;
use crate::tui::command_palette::fuzzy_score;
use crate::tui::popup::{clear_popup_with_guards, popup_block};

const MAX_VISIBLE_FILES: usize = 8;

#[derive(Default)]
pub(in crate::tui) struct FilePickerUi {
    pub(super) open: bool,
    pub(super) query: String,
    pub(super) token_start: usize,
    pub(super) token_end: usize,
    pub(super) line_suffix: String,
    pub(super) candidates: Vec<String>,
    pub(super) selected: usize,
    pub(super) request_seq: u64,
    pub(super) loading: bool,
    frecency: HashMap<String, (u32, u64)>,
    frecency_tick: u64,
}

impl FilePickerUi {
    pub(super) fn close(&mut self) {
        self.open = false;
        self.candidates.clear();
        self.selected = 0;
        self.loading = false;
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
        scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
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

impl App {
    pub(super) fn update_file_picker(&mut self) {
        if self.dsh.is_some()
            || self.discovery.picker.is_some()
            || self.discovery_modal_open()
            || self.workbench.is_some()
            || self.loading.is_some()
        {
            self.p1.file_picker.close();
            return;
        }
        let Some((token_start, token_end, query, line_suffix)) =
            active_at_mention(self.input.text(), self.input.cursor())
        else {
            self.p1.file_picker.close();
            return;
        };
        let query_changed = !self.p1.file_picker.open || self.p1.file_picker.query != query;
        self.p1.file_picker.open = true;
        self.p1.file_picker.token_start = token_start;
        self.p1.file_picker.token_end = token_end;
        self.p1.file_picker.line_suffix = line_suffix;
        if !query_changed {
            return;
        }
        self.p1.file_picker.query = query.clone();
        self.p1.file_picker.selected = 0;
        // 查询变更时立即停用旧候选，防止异步回包前误插上一轮路径（P2 · OC-08）。
        self.p1.file_picker.candidates.clear();
        self.p1.file_picker.loading = false;
        self.p1.file_picker.request_seq = self.p1.file_picker.request_seq.wrapping_add(1);
        let seq = self.p1.file_picker.request_seq;
        if let Some(app) = &self.application {
            if let Ok(value) = app.file_browser().search(&query) {
                let paths = extract_paths(&value);
                self.p1.file_picker.apply_ranked_paths(paths, &query);
            }
        } else if let (Some(native), Some(ui)) = (&self.native, self.event_sender.clone())
            && native.online
        {
            self.p1.file_picker.loading = true;
            let client = native.client.clone();
            thread::spawn(move || {
                let paths = client
                    .call("files.search", &serde_json::json!({"query": query}))
                    .ok()
                    .map(|val| extract_paths(&val))
                    .unwrap_or_default();
                let _ = ui.send(UiEvent::FileSearchLoaded { seq, paths });
            });
        }
    }

    pub(super) fn apply_file_search_results(&mut self, seq: u64, paths: Vec<String>) {
        if !self.p1.file_picker.open || self.p1.file_picker.request_seq != seq {
            return;
        }
        self.p1.file_picker.loading = false;
        let query = self.p1.file_picker.query.clone();
        self.p1.file_picker.apply_ranked_paths(paths, &query);
    }

    pub(super) fn handle_file_picker_key(&mut self, key: KeyEvent) -> bool {
        if !self.p1.file_picker.open {
            return false;
        }
        let len = self.p1.file_picker.candidates.len();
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
                let picker = &self.p1.file_picker;
                if !active_at_mention(self.input.text(), self.input.cursor()).is_some_and(
                    |(start, end, query, suffix)| {
                        start == picker.token_start
                            && end == picker.token_end
                            && query == picker.query
                            && suffix == picker.line_suffix
                    },
                ) {
                    self.update_file_picker();
                    return true;
                }
                if !self.p1.file_picker.loading && len > 0 {
                    let path = self.p1.file_picker.candidates[self.p1.file_picker.selected].clone();
                    let start = self.p1.file_picker.token_start;
                    let end = self.p1.file_picker.token_end;
                    let suffix = self.p1.file_picker.line_suffix.clone();
                    self.p1.file_picker.record_pick(&path);
                    self.p1.file_picker.close();
                    let replacement = format!("@{path}{suffix} ");
                    let replacement = if self.input.text()[end..].starts_with(char::is_whitespace) {
                        replacement.trim_end()
                    } else {
                        &replacement
                    };
                    self.input.replace_range(start, end, replacement);
                }
                true
            }
            _ => false,
        }
    }

    pub(super) fn draw_file_picker(&self, frame: &mut Frame) {
        if !self.p1.file_picker.open || self.input_area.width < 12 || self.input_area.y < 4 {
            return;
        }
        let picker = &self.p1.file_picker;
        let rows = picker.candidates.len().clamp(1, MAX_VISIBLE_FILES);
        let height = (rows as u16 + 4).min(self.input_area.y);
        if height < 4 {
            return;
        }
        let width = self.input_area.width.min(72);
        let rect = Rect::new(self.input_area.x, self.input_area.y - height, width, height);
        clear_popup_with_guards(frame, rect);
        let block = popup_block(self.locale.text("tui.file_picker_title"));
        let inner = block.inner(rect);
        frame.render_widget(block, rect);

        let mut lines = Vec::new();
        if picker.candidates.is_empty() {
            lines.push(Line::from(Span::styled(
                self.locale.text("tui.file_picker_empty").to_owned(),
                theme::style(theme::Role::Dim),
            )));
        } else {
            let visible = (inner.height as usize).saturating_sub(2).max(1);
            let scroll = picker.selected.saturating_add(1).saturating_sub(visible);
            for (idx, path) in picker
                .candidates
                .iter()
                .enumerate()
                .skip(scroll)
                .take(visible)
            {
                let style = if idx == picker.selected {
                    theme::style(theme::Role::Selected)
                } else {
                    Style::default()
                };
                lines.push(Line::from(Span::styled(format!("@{path}"), style)));
            }
        }
        lines.push(Line::from(""));
        lines.push(Line::from(Span::styled(
            self.locale.text("tui.file_picker_footer").to_owned(),
            theme::style(theme::Role::Dim),
        )));
        frame.render_widget(Paragraph::new(lines), inner);
    }
}

fn extract_paths(value: &serde_json::Value) -> Vec<String> {
    value["paths"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|v| v.as_str().map(str::to_owned))
        .collect()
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
