//! GFM 表格渲染（Grok 风格全框线、比例列宽、单元格多行折行、行间分隔线）与
//! 会话内表格快捷复制动作栏（TSV / CSV / HTML / Markdown）。

use std::sync::Arc;

use clat_core::client_ports::presentation::LocaleContext;
use ratatui::style::Modifier;
use ratatui::text::{Line, Span};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

use super::parse_inline;
use crate::tui::{glyphs, osc8, theme};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ColumnAlign {
    Left,
    Center,
    Right,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TableCopyFormat {
    Tsv,
    Csv,
    Html,
    Markdown,
}

impl TableCopyFormat {
    pub(crate) const ALL: [Self; 4] = [Self::Tsv, Self::Csv, Self::Html, Self::Markdown];

    pub(crate) const fn label_key(self) -> &'static str {
        match self {
            Self::Tsv => "tui.table_copy_tsv",
            Self::Csv => "tui.table_copy_csv",
            Self::Html => "tui.table_copy_html",
            Self::Markdown => "tui.table_copy_markdown",
        }
    }

    pub(crate) const fn format_name(self) -> &'static str {
        match self {
            Self::Tsv => "TSV",
            Self::Csv => "CSV",
            Self::Html => "HTML",
            Self::Markdown => "Markdown",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct TableData {
    headers_plain: Vec<String>,
    headers_raw: Vec<String>,
    aligns: Vec<ColumnAlign>,
    rows_plain: Vec<Vec<String>>,
    rows_raw: Vec<Vec<String>>,
}

impl TableData {
    pub(crate) fn format(&self, fmt: TableCopyFormat) -> String {
        match fmt {
            TableCopyFormat::Tsv => self.to_tsv(),
            TableCopyFormat::Csv => self.to_csv(),
            TableCopyFormat::Html => self.to_html(),
            TableCopyFormat::Markdown => self.to_markdown(),
        }
    }

    pub(crate) fn to_tsv(&self) -> String {
        let mut lines = Vec::with_capacity(self.rows_plain.len() + 1);
        lines.push(join_tsv_row(&self.headers_plain));
        for row in &self.rows_plain {
            lines.push(join_tsv_row(row));
        }
        lines.join("\n")
    }

    pub(crate) fn to_csv(&self) -> String {
        let mut lines = Vec::with_capacity(self.rows_plain.len() + 1);
        lines.push(join_csv_row(&self.headers_plain));
        for row in &self.rows_plain {
            lines.push(join_csv_row(row));
        }
        lines.join("\n")
    }

    pub(crate) fn to_html(&self) -> String {
        let mut out = String::from("<table>\n<thead>\n<tr>");
        for cell in &self.headers_plain {
            out.push_str("<th>");
            out.push_str(&escape_html(cell));
            out.push_str("</th>");
        }
        out.push_str("</tr>\n</thead>\n<tbody>\n");
        for row in &self.rows_plain {
            out.push_str("<tr>");
            for cell in row {
                out.push_str("<td>");
                out.push_str(&escape_html(cell));
                out.push_str("</td>");
            }
            out.push_str("</tr>\n");
        }
        out.push_str("</tbody>\n</table>");
        out
    }

    pub(crate) fn to_markdown(&self) -> String {
        let mut lines = Vec::with_capacity(self.rows_raw.len() + 2);
        lines.push(join_md_row(&self.headers_raw));
        let sep: Vec<&str> = self
            .aligns
            .iter()
            .map(|align| match align {
                ColumnAlign::Left => "---",
                ColumnAlign::Center => ":---:",
                ColumnAlign::Right => "---:",
            })
            .collect();
        lines.push(format!("| {} |", sep.join(" | ")));
        for row in &self.rows_raw {
            lines.push(join_md_row(row));
        }
        lines.join("\n")
    }
}

#[derive(Clone, Debug)]
pub(crate) struct TableActionButton {
    pub(crate) column: usize,
    pub(crate) width: usize,
    pub(crate) format: TableCopyFormat,
}

#[derive(Clone, Debug)]
pub(crate) struct RenderedTableBar {
    pub(crate) row: usize,
    pub(crate) buttons: Vec<TableActionButton>,
    pub(crate) data: Arc<TableData>,
}

struct BoxChars {
    tl: &'static str,
    tt: &'static str,
    tr: &'static str,
    h: &'static str,
    v: &'static str,
    ml: &'static str,
    mx: &'static str,
    mr: &'static str,
    bl: &'static str,
    bt: &'static str,
    br: &'static str,
}

fn box_chars() -> BoxChars {
    if glyphs::legacy() {
        BoxChars {
            tl: "+",
            tt: "+",
            tr: "+",
            h: "-",
            v: "|",
            ml: "+",
            mx: "+",
            mr: "+",
            bl: "+",
            bt: "+",
            br: "+",
        }
    } else {
        BoxChars {
            tl: "┌",
            tt: "┬",
            tr: "┐",
            h: "─",
            v: "│",
            ml: "├",
            mx: "┼",
            mr: "┤",
            bl: "└",
            bt: "┴",
            br: "┘",
        }
    }
}

/// 把 `| a | b |` 拆成单元格（去掉首尾管道）。
fn split_table_row(line: &str) -> Vec<String> {
    let mut body = line.trim();
    body = body.strip_prefix('|').unwrap_or(body);
    body = body.strip_suffix('|').unwrap_or(body);
    body.split('|').map(|cell| cell.trim().to_owned()).collect()
}

fn parse_delimiter(cells: &[String]) -> Option<Vec<ColumnAlign>> {
    if cells.is_empty() {
        return None;
    }
    cells
        .iter()
        .map(|cell| {
            let left = cell.starts_with(':');
            let right = cell.ends_with(':');
            let dashes = &cell[usize::from(left)..cell.len() - usize::from(right)];
            if dashes.is_empty() || !dashes.chars().all(|ch| ch == '-') {
                return None;
            }
            Some(match (left, right) {
                (true, true) => ColumnAlign::Center,
                (false, true) => ColumnAlign::Right,
                _ => ColumnAlign::Left,
            })
        })
        .collect()
}

fn plain_cell(cell: &str) -> String {
    parse_inline(cell)
        .into_iter()
        .map(|(text, _)| text)
        .collect()
}

fn parse_table_data(rows: &[String]) -> Option<TableData> {
    if rows.len() < 2 {
        return None;
    }
    let headers_raw = split_table_row(&rows[0]);
    let aligns = parse_delimiter(&split_table_row(&rows[1]))?;
    let columns = headers_raw.len();
    if columns == 0 || aligns.len() != columns {
        return None;
    }
    let rows_raw: Vec<Vec<String>> = rows[2..]
        .iter()
        .map(|row| {
            let mut cells = split_table_row(row);
            cells.resize(columns, String::new());
            cells
        })
        .collect();
    let headers_plain = headers_raw.iter().map(|c| plain_cell(c)).collect();
    let rows_plain = rows_raw
        .iter()
        .map(|row| row.iter().map(|c| plain_cell(c)).collect())
        .collect();
    Some(TableData {
        headers_plain,
        headers_raw,
        aligns,
        rows_plain,
        rows_raw,
    })
}

/// 按 Grok 比例列宽策略计算各列宽度：短列保持紧凑，长列拿到剩余预算优雅折行。
fn fit_column_widths(data: &TableData, max_width: usize) -> Option<Vec<usize>> {
    let columns = data.headers_plain.len();
    let overhead = columns.saturating_mul(3).saturating_add(1);
    if max_width < overhead.saturating_add(columns) {
        return None;
    }
    let budget = max_width - overhead;
    let mut natural = vec![1usize; columns];
    let mut min_word = vec![1usize; columns];
    let mut hard_floor = vec![1usize; columns];

    let all_rows = std::iter::once(&data.headers_plain).chain(data.rows_plain.iter());
    for row in all_rows {
        for (col, cell) in row.iter().enumerate() {
            natural[col] = natural[col].max(UnicodeWidthStr::width(cell.as_str()));
            for word in cell.split_whitespace() {
                min_word[col] = min_word[col].max(UnicodeWidthStr::width(word));
            }
            for g in cell.graphemes(true) {
                hard_floor[col] = hard_floor[col].max(UnicodeWidthStr::width(g).max(1));
            }
        }
    }

    if natural.iter().sum::<usize>() <= budget {
        return Some(natural);
    }
    if hard_floor.iter().sum::<usize>() > budget {
        return None;
    }
    let (base, target) = if min_word.iter().sum::<usize>() > budget {
        (hard_floor, min_word)
    } else {
        (min_word, natural)
    };
    Some(distribute_widths(&base, &target, budget))
}

fn distribute_widths(base: &[usize], target: &[usize], budget: usize) -> Vec<usize> {
    let base_sum: usize = base.iter().sum();
    let extra_budget = budget.saturating_sub(base_sum);
    let wants: Vec<usize> = target
        .iter()
        .zip(base)
        .map(|(&t, &b)| t.saturating_sub(b))
        .collect();
    let want_sum: usize = wants.iter().sum();
    let mut widths = base.to_vec();
    if want_sum == 0 || extra_budget == 0 {
        return widths;
    }
    for (w, &want) in widths.iter_mut().zip(&wants) {
        *w += want.saturating_mul(extra_budget) / want_sum;
    }
    let used: usize = widths.iter().sum();
    let mut rem = budget.saturating_sub(used);
    let mut order: Vec<usize> = (0..widths.len()).collect();
    order.sort_by(|&a, &b| {
        target[b]
            .saturating_sub(widths[b])
            .cmp(&target[a].saturating_sub(widths[a]))
    });
    for idx in order {
        if rem == 0 {
            break;
        }
        if widths[idx] < target[idx] {
            widths[idx] += 1;
            rem -= 1;
        }
    }
    widths
}

fn border_line(widths: &[usize], left: &str, mid: &str, right: &str, horiz: &str) -> Line<'static> {
    let mut text = String::from(left);
    for (index, &w) in widths.iter().enumerate() {
        if index > 0 {
            text.push_str(mid);
        }
        text.push_str(&horiz.repeat(w + 2));
    }
    text.push_str(right);
    Line::from(Span::styled(text, theme::style(theme::Role::Faint)))
}

fn push_styled_char(target: &mut Vec<Span<'static>>, ch: char, style: ratatui::style::Style) {
    if let Some(last) = target.last_mut().filter(|s| s.style == style) {
        last.content.to_mut().push(ch);
    } else {
        target.push(Span::styled(ch.to_string(), style));
    }
}

struct CellWrap {
    width: usize,
    lines: Vec<Line<'static>>,
    current: Vec<Span<'static>>,
    current_w: usize,
    word: Vec<Span<'static>>,
    word_w: usize,
}

impl CellWrap {
    fn new(width: usize) -> Self {
        Self {
            width: width.max(1),
            lines: Vec::new(),
            current: Vec::new(),
            current_w: 0,
            word: Vec::new(),
            word_w: 0,
        }
    }

    fn flush_line(&mut self) {
        self.lines
            .push(Line::from(std::mem::take(&mut self.current)));
        self.current_w = 0;
    }

    fn flush_word(&mut self) {
        if self.word.is_empty() {
            return;
        }
        if self.current_w > 0 && self.current_w + self.word_w > self.width {
            self.flush_line();
        }
        self.current.append(&mut self.word);
        self.current_w += self.word_w;
        self.word_w = 0;
    }

    fn push_char(&mut self, ch: char, style: ratatui::style::Style) {
        use unicode_width::UnicodeWidthChar;
        let cw = UnicodeWidthChar::width(ch).unwrap_or(0);
        if ch == ' ' {
            self.flush_word();
            if self.current_w > 0 && self.current_w + 1 <= self.width {
                push_styled_char(&mut self.current, ' ', style);
                self.current_w += 1;
            }
            return;
        }
        if cw >= 2 {
            self.flush_word();
            if self.current_w > 0 && self.current_w + cw > self.width {
                self.flush_line();
            }
            push_styled_char(&mut self.current, ch, style);
            self.current_w += cw;
            return;
        }
        if self.word_w + cw > self.width {
            self.flush_word();
            if self.current_w > 0 {
                self.flush_line();
            }
        }
        push_styled_char(&mut self.word, ch, style);
        self.word_w += cw;
    }

    fn finish(mut self) -> Vec<Line<'static>> {
        self.flush_word();
        if !self.current.is_empty() || self.lines.is_empty() {
            self.flush_line();
        }
        self.lines
    }
}

/// 单元格严格按列宽折行：保留行内样式与链接标记，但绝不因标点禁则撑破列宽，
/// 保证每条表格竖线 `│` 逐列对齐。
fn wrap_cell(raw: &str, width: usize, is_header: bool) -> Vec<Line<'static>> {
    let mut segments = parse_inline(raw);
    if is_header {
        let bold = theme::style(theme::Role::Bold);
        for (_, style) in &mut segments {
            *style = style.patch(bold);
        }
    }
    if segments.is_empty() {
        return vec![Line::from("")];
    }
    let mut linked = Line::from(
        segments
            .into_iter()
            .map(|(text, style)| Span::styled(text, style))
            .collect::<Vec<_>>(),
    );
    osc8::tag_plain_links(&mut linked);
    let mut state = CellWrap::new(width);
    for span in &linked.spans {
        for ch in span.content.chars() {
            state.push_char(ch, span.style);
        }
    }
    state.finish()
}

fn render_data_row(
    raw_cells: &[String],
    widths: &[usize],
    aligns: &[ColumnAlign],
    is_header: bool,
    vert: &str,
) -> Vec<Line<'static>> {
    let border_style = theme::style(theme::Role::Faint);
    let wrapped: Vec<Vec<Line<'static>>> = raw_cells
        .iter()
        .enumerate()
        .map(|(col, cell)| wrap_cell(cell, widths[col], is_header))
        .collect();
    let height = wrapped.iter().map(Vec::len).max().unwrap_or(1).max(1);
    let mut out = Vec::with_capacity(height);
    for line_idx in 0..height {
        let mut spans = vec![Span::styled(vert.to_owned(), border_style)];
        for (col, cell_lines) in wrapped.iter().enumerate() {
            let w = widths[col];
            spans.push(Span::raw(" "));
            if let Some(cell_line) = cell_lines.get(line_idx) {
                let text_w: usize = cell_line.spans.iter().map(Span::width).sum();
                let pad = w.saturating_sub(text_w);
                let (left_pad, right_pad) = match aligns[col] {
                    ColumnAlign::Left => (0, pad),
                    ColumnAlign::Center => (pad / 2, pad - pad / 2),
                    ColumnAlign::Right => (pad, 0),
                };
                if left_pad > 0 {
                    spans.push(Span::raw(" ".repeat(left_pad)));
                }
                spans.extend(cell_line.spans.iter().cloned());
                if right_pad > 0 {
                    spans.push(Span::raw(" ".repeat(right_pad)));
                }
            } else {
                spans.push(Span::raw(" ".repeat(w)));
            }
            spans.push(Span::raw(" "));
            spans.push(Span::styled(vert.to_owned(), border_style));
        }
        out.push(Line::from(spans));
    }
    out
}

fn build_action_bar(
    width: usize,
    locale: LocaleContext,
    data: TableData,
    row: usize,
) -> (Line<'static>, RenderedTableBar) {
    let marker = glyphs::choose("◇", "*");
    let prefix = format!("{marker} {}", locale.text("tui.table_label"));
    let prefix_w = UnicodeWidthStr::width(prefix.as_str());
    let mut spans = vec![Span::styled(prefix, theme::style(theme::Role::Faint))];
    let mut buttons = Vec::new();
    let mut cursor = prefix_w;

    for format in TableCopyFormat::ALL {
        let label = format!("[{}]", locale.text(format.label_key()));
        let label_w = UnicodeWidthStr::width(label.as_str());
        let gap = 2usize;
        if cursor + gap + label_w > width {
            break;
        }
        spans.push(Span::raw("  "));
        cursor += gap;
        spans.push(Span::styled(
            label,
            theme::style(theme::Role::Dim).add_modifier(Modifier::empty()),
        ));
        buttons.push(TableActionButton {
            column: cursor,
            width: label_w,
            format,
        });
        cursor += label_w;
    }

    (
        Line::from(spans),
        RenderedTableBar {
            row,
            buttons,
            data: Arc::new(data),
        },
    )
}

/// 渲染 GFM 表格（可选在底边框下方附带交互复制动作栏）。
pub(super) fn render_table(
    rows: &[String],
    width: usize,
    action_locale: Option<LocaleContext>,
    base_row: usize,
) -> Option<(Vec<Line<'static>>, Option<RenderedTableBar>)> {
    let data = parse_table_data(rows)?;
    let widths = fit_column_widths(&data, width)?;
    let b = box_chars();

    let mut out = Vec::new();
    out.push(border_line(&widths, b.tl, b.tt, b.tr, b.h));
    out.extend(render_data_row(
        &data.headers_raw,
        &widths,
        &data.aligns,
        true,
        b.v,
    ));
    out.push(border_line(&widths, b.ml, b.mx, b.mr, b.h));
    for (idx, row) in data.rows_raw.iter().enumerate() {
        out.extend(render_data_row(row, &widths, &data.aligns, false, b.v));
        if idx + 1 < data.rows_raw.len() {
            out.push(border_line(&widths, b.ml, b.mx, b.mr, b.h));
        }
    }
    out.push(border_line(&widths, b.bl, b.bt, b.br, b.h));

    let bar = action_locale.map(|locale| {
        let bar_row = base_row + out.len();
        let (line, bar) = build_action_bar(width, locale, data, bar_row);
        out.push(line);
        bar
    });
    Some((out, bar))
}

fn join_tsv_row(cells: &[String]) -> String {
    cells
        .iter()
        .map(|cell| cell.replace(['\t', '\r', '\n'], " "))
        .collect::<Vec<_>>()
        .join("\t")
}

fn join_csv_row(cells: &[String]) -> String {
    cells
        .iter()
        .map(|cell| {
            if cell.contains([',', '"', '\n', '\r']) {
                format!("\"{}\"", cell.replace('"', "\"\""))
            } else {
                cell.clone()
            }
        })
        .collect::<Vec<_>>()
        .join(",")
}

fn escape_html(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            other => out.push(other),
        }
    }
    out
}

fn join_md_row(cells: &[String]) -> String {
    let escaped: Vec<String> = cells
        .iter()
        .map(|cell| cell.replace('|', "\\|").replace(['\r', '\n'], " "))
        .collect();
    format!("| {} |", escaped.join(" | "))
}
