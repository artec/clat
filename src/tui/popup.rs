mod arguments;
use super::*;
pub(super) use arguments::edit_preview;
#[cfg(test)]
pub(crate) use arguments::tool_argument_lines;
pub(crate) use arguments::tool_argument_lines_localized;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

/// 选择器单行的统一几何（VP-3 四轮定稿 + 2026-09-04 负责人五轮微调）：
/// `✓` **永远紧贴名称之前的固定列**——统一规则锚定名称、不绑定行首
/// 或数字列。本函数是无数字列形态（permission 等列表）：` ✓ 名称`
/// ——✓ 前必须有一个空格（不顶行首左边）、✓ 与名称之间恰好一个
/// 空格；未选中该列留空。有数字列的列表（model/session picker）用
/// [`numbered_picker_row`]（`1 ✓ 名称`，数字在 ✓ 前）。正文占满剩余
/// 内宽（超宽省略号截断），导航态整行应用样式时背景横贯内宽。
/// 字形 `✓` = U+2713 纯文本形，禁 emoji 变体选择符。
pub(crate) fn picker_row(body: &str, current: bool, width: usize) -> String {
    if width == 0 {
        return String::new();
    }
    let marker = if current { '✓' } else { ' ' };
    if width == 1 {
        return marker.to_string();
    }
    fill_display_row(&format!(" {marker} {body}"), width)
}

/// 有数字列的行（VP-3 四轮定稿）：`✓` 锚定名称，居数字列之后、名称
/// 之前——`{number} {✓| }{body}`；未选中该列留空。
pub(crate) fn numbered_picker_row(number: &str, body: &str, current: bool, width: usize) -> String {
    if width == 0 {
        return String::new();
    }
    let marker = if current { '✓' } else { ' ' };
    fill_display_row(&format!("{number} {marker} {body}"), width)
}

/// 截断并补白占满 `width` 显示宽——导航背景条因此横贯整行内宽。
fn fill_display_row(body: &str, width: usize) -> String {
    let body = truncate_display_width(body, width);
    let padding = " ".repeat(width.saturating_sub(UnicodeWidthStr::width(body.as_str())));
    format!("{body}{padding}")
}

/// 截断并补白到恰好 `width` 显示宽（超宽省略号截断）——固定列宽的
/// 名称单元用：hint 起排位置因此恒定，不随名称长度漂移。
pub(crate) fn fit_display_width(text: &str, width: usize) -> String {
    let truncated = truncate_display_width(text, width);
    let padding = " ".repeat(width.saturating_sub(UnicodeWidthStr::width(truncated.as_str())));
    format!("{truncated}{padding}")
}

/// 超宽省略号截断到 ≤ `max` 显示宽。TITLE-CUT-1：会话右标题等纯视觉
/// 省略统一走此宽度感知入口（不按 chars 计数——CJK 标题会溢出预算列）。
/// R1-F3（2026-10-18 返工）：按 grapheme cluster 迭代并以整簇计量宽度
/// ——旧实现先按整串 `UnicodeWidthStr` 判宽、截取却逐 char 累加
/// `UnicodeWidthChar`，会把 ZWJ emoji 簇拆成 `a👩‍…`。截断后剥尾部
/// 零宽/空白簇再补省略号，避免 `…` 前悬挂空格。
pub(crate) fn truncate_display_width(text: &str, max: usize) -> String {
    use unicode_segmentation::UnicodeSegmentation;
    if max == 0 {
        return String::new();
    }
    if UnicodeWidthStr::width(text) <= max {
        return text.to_owned();
    }
    let mut out = String::new();
    let mut used = 0usize;
    for cluster in text.graphemes(true) {
        let width = UnicodeWidthStr::width(cluster);
        if used + width > max.saturating_sub(1) {
            break;
        }
        out.push_str(cluster);
        used += width;
    }
    let trimmed = out.trim_end();
    let mut result = String::with_capacity(trimmed.len() + 3);
    result.push_str(trimmed);
    result.push('…');
    result
}

/// 权限对话框的参数字段摘要：对象时列出全部顶层键（截断到 10 个
/// 并标注剩余数），非对象（字符串/数字等）返回 None——摘要只在
/// 键存在时才有意义。危险目标（command/path/url 等）可能藏在长
/// JSON 深处，顶层键一览让批准前不可错过。
pub(super) fn top_level_argument_keys(
    arguments: &serde_json::Value,
    locale: LocaleContext,
) -> Option<String> {
    let map = arguments.as_object()?;
    if map.is_empty() {
        return None;
    }
    let mut keys: Vec<&str> = map.keys().map(String::as_str).collect();
    keys.sort_unstable();
    let shown: Vec<&str> = keys.iter().take(10).copied().collect();
    let mut summary = shown.join(", ");
    if keys.len() > 10 {
        summary.push_str(
            &locale.render(&UiMessage::new("tui.more_fields").arg("count", keys.len() - 10)),
        );
    }
    Some(summary)
}

/// 权限对话框的写/执行工具专用预览。返回 None 表示该工具不适用
/// （回退完整 JSON）。预览行就是被审阅的参数：强制滚动与批准解锁
/// 逻辑对它一视同仁——渲染形式变了，审阅义务不变。
///
/// NWE-04：命令/路径/内容一律**逻辑行拆分 + wrap_text 换行**——
/// 未换行的超长命令尾部会被水平裁掉，而审阅计数只有 1 行，批准
/// 在用户没看到命令尾部时就解锁。控制字符（\n、\t 之外）转成
/// 可见的 ^X 记法，不可再藏。
/// 工具参数的结构化呈现（edit_file 迷你 diff / write_file 全文 /
/// run_command `$ cmd`）。权限对话框审阅与转录工具卡共用同一渲染器
/// （phase-1 P1-4：预览即卡片正文）。
/// 扩展“从首行起连续看过”的区间。新视口与既有区间相接/重叠时
/// 才前进；跳过中间行（例如直接 End）不能伪造完整审阅。
pub(super) fn advance_reviewed_through(reviewed_through: usize, start: usize, end: usize) -> usize {
    if start <= reviewed_through {
        reviewed_through.max(end)
    } else {
        reviewed_through
    }
}

pub(crate) fn wrap_text(text: &str, width: usize) -> Vec<String> {
    if text.is_empty() {
        return vec![String::new()];
    }
    let mut result = Vec::new();
    for source_line in text.split('\n') {
        if source_line.is_empty() {
            result.push(String::new());
            continue;
        }
        let mut current = String::new();
        let mut current_width = 0usize;
        for ch in source_line.chars() {
            let ch_width = UnicodeWidthChar::width(ch).unwrap_or(0);
            if current_width > 0 && current_width + ch_width > width {
                result.push(std::mem::take(&mut current));
                current_width = 0;
            }
            current.push(ch);
            current_width += ch_width;
        }
        result.push(current);
    }
    result
}

/// 弹出窗与屏幕左右边缘的最小留白（列）。纯百分比布局在窄终端/
/// 分屏下会退化：94% 在 60 列下每侧仅 1 列、40 列下为 0，对话框
/// 直接贴住左右墙。所有弹出窗共用这一下限，宽度不够时收缩对话框
/// 并保持居中，而不是牺牲边距。
pub(crate) const POPUP_H_MARGIN: u16 = 4;

/// 弹窗上下不贴屏幕上下沿的最少行数（与 `POPUP_H_MARGIN` 对称的垂直
/// 边距；弹窗规范 2026-08-19：四边间距）。终端高度放不下时不硬挤
/// 没——按旧钳制退化（见 `centered_rect`）。
pub(crate) const POPUP_V_MARGIN: u16 = 2;
thread_local! { pub(super) static COMPACT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) }; }

/// 垂直边距钳制生效所需的最低弹窗高度：更矮的终端保留旧行为。
const MIN_POPUP_HEIGHT: u16 = 6;

/// 钳制生效所需的最低对话框宽度：更窄的终端连"边距 + 可用宽度"
/// 都放不下，保留百分比行为，不把对话框挤没。
const MIN_POPUP_WIDTH: u16 = 16;

/// 紧凑态水平内边距。标准态见 [`modal_h_pad`]。
/// 手工换行必须扣除 `2 × modal_h_pad()`，与 `modal_block` 的 padding 同源。
pub(crate) const POPUP_TEXT_PADDING: u16 = 1;

/// 弹窗水平内边距：标准 2 列，用户紧凑偏好为 1 列。不随自动矮屏改写偏好。
pub(crate) fn modal_h_pad() -> u16 {
    if COMPACT.get() {
        POPUP_TEXT_PADDING
    } else {
        POPUP_TEXT_PADDING + 1
    }
}

/// 弹窗顶部呼吸行。标准态 1 行，紧凑态 0。底边保持 0，避免既有
/// “内容行 + 双边框”高度把脚注裁掉。
pub(crate) fn modal_v_pad() -> u16 {
    u16::from(!COMPACT.get())
}

/// 普通弹窗使用中性主题边框，风险确认通过 modal_block 显式指定。
pub(crate) fn popup_block(title: &str) -> Block<'static> {
    modal_block(title, false)
}
pub(crate) fn modal_block(title: &str, risk: bool) -> Block<'static> {
    let p = theme::current();
    let warning = Style::default().fg(if risk {
        p.accent_warning
    } else {
        p.modal_border
    });
    Block::default()
        .borders(Borders::ALL)
        .border_type(glyphs::border_type())
        .style(Style::default().bg(p.bg_base).fg(p.text_primary))
        .title(format!(" {title} "))
        .title_style(
            Style::default()
                .fg(p.text_primary)
                .bg(p.bg_highlight)
                .add_modifier(Modifier::BOLD),
        )
        .border_style(warning)
        .padding(Padding::new(modal_h_pad(), modal_h_pad(), modal_v_pad(), 0))
}

/// 弹窗清屏垫边（wide-glyph guard，CP-3 收窄 2026-09-02）：Clear 范围
/// 左右各扩一列（钳制在终端区域内），上下不扩。跨在弹窗左边框起点上
/// 的宽字符（CJK/emoji 占 2 列，起点格在 Clear 范围之外）会让 ratatui
/// diff 的 `to_skip` 吞掉边框列的更新——上一帧的字形铺进边框列，本帧
/// │ 不再补发，左边线被吃掉（用户实测：仅左边线受损，弹窗内部不受影
/// 响；右侧因起点格在 Clear 范围内天然安全，扩列是末列宽字符换行类
/// 的廉价保险）。起点格被一并清掉后，diff 正常发出边框更新。
/// 历史实现曾在上下各扩一行——那是无事故依据的纯视觉对称（注释也未
/// 论证）：宽字形溢出与 `to_skip` 吞更新均为纯列向机制，字形不纵向
/// 跨行，上下守卫零防护价值、每侧白占一行底层 UI 的可见内容
///（2026-09-02 负责人裁定收窄，守卫几何测试锁形）。
pub(crate) fn clear_popup_with_guards(frame: &mut Frame, rect: Rect) {
    let area = frame.area();
    let left = rect.x.saturating_sub(1).max(area.x);
    let right = rect.right().saturating_add(1).min(area.right());
    if right <= left || rect.height == 0 {
        frame.render_widget(Clear, rect);
        return;
    }
    frame.render_widget(
        Clear,
        Rect {
            x: left,
            width: right - left,
            y: rect.y,
            height: rect.height,
        },
    );
}

/// 弹窗在给定终端内的最大可用高度（垂直边距感知）：放得下边距时为
/// `area.height - 2×POPUP_V_MARGIN`，终端过矮时退化为整屏高。这是
/// 弹窗高度的唯一预算来源——`centered_rect` 的钳制与所有弹窗内容方
/// 的分页/行数预算必须共用同一函数，否则预算与实际渲染高度错位
/// （真实回归：权限弹窗分页按 `area.height - 2` 旧预算计算，而
/// centered_rect 钳到 `area.height - 4`——End 翻到底时页底两行渲染
/// 在框外，永远看不到最后两行）。
pub(crate) fn popup_height_cap(area: Rect) -> u16 {
    let bounded = area
        .height
        .saturating_sub(if COMPACT.get() { 2 } else { 2 * POPUP_V_MARGIN });
    if bounded >= MIN_POPUP_HEIGHT {
        bounded.min(area.height)
    } else {
        area.height
    }
}

/// 弹窗水平切分的实际宽度（列）：与 [`centered_rect`] 同一 Layout 与
/// `POPUP_H_MARGIN` 钳制，供"行数依赖内宽、而矩形高度又依赖行数"的
/// 内容驱动弹窗先行取宽（一致性由
/// `popup_width_matches_centered_rect` 锁定，不共代码路径是为了不动
/// 既有渲染的百分比取整行为）。
pub(crate) fn popup_width(percent_x: u16, area: Rect) -> u16 {
    let horizontal = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Percentage((100 - percent_x) / 2),
            Constraint::Percentage(percent_x),
            Constraint::Percentage((100 - percent_x) / 2),
        ])
        .split(area);
    let mut width = horizontal[1].width;
    let bounded = area.width.saturating_sub(2 * POPUP_H_MARGIN);
    if width > bounded && bounded >= MIN_POPUP_WIDTH {
        width = bounded;
    }
    width
}

/// 内容驱动弹窗的内宽（列）：弹窗宽减边框 2 列与内边距
/// 2×POPUP_TEXT_PADDING。内容折行宽度与实际渲染矩形必须同源，否则
/// 预算行数与真实可放行数错位（权限弹窗分页曾因此翻不到底）。
pub(crate) fn popup_inner_width(percent_x: u16, area: Rect) -> usize {
    popup_width(percent_x, area).saturating_sub(2 + 2 * modal_h_pad()) as usize
}

/// 内容驱动弹窗高度：内容行数 + 边框 2 行 + 空行 1 行 + 脚注 1 行 +
/// 顶部呼吸行，钳在 [`popup_height_cap`] 预算内。短内容得到小框，
/// 长内容贴满预算后继续滚动。呼吸行只加在外框上，内文行数保持不变。
pub(crate) fn content_dialog_height(content_lines: usize, area: Rect) -> u16 {
    modal_outer_height(
        (content_lines as u16).saturating_add(2),
        popup_height_cap(area),
    )
}

/// 内文行数换成外框高度：边框 2 行 + 顶部呼吸行，再钳到 `cap`。
pub(crate) fn modal_outer_height(inner_lines: u16, cap: u16) -> u16 {
    inner_lines.saturating_add(2 + modal_v_pad()).min(cap)
}

/// 外框去掉边框和顶部呼吸行后，段落真正画得下的行数。
pub(crate) fn modal_inner_rows(outer_height: u16) -> usize {
    usize::from(outer_height.saturating_sub(2 + modal_v_pad()))
}

/// 再扣掉脚注前的空行和脚注本身。
pub(crate) fn modal_body_rows(outer_height: u16) -> usize {
    modal_inner_rows(outer_height).saturating_sub(2)
}

pub(crate) fn centered_rect(percent_x: u16, height: u16, area: Rect) -> Rect {
    let height = height.min(popup_height_cap(area));
    let top = area.height.saturating_sub(height) / 2;
    let vertical = Rect::new(area.x, area.y + top, area.width, height.min(area.height));
    let horizontal = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Percentage((100 - percent_x) / 2),
            Constraint::Percentage(percent_x),
            Constraint::Percentage((100 - percent_x) / 2),
        ])
        .split(vertical);
    let mut rect = horizontal[1];
    let bounded = area.width.saturating_sub(2 * POPUP_H_MARGIN);
    if rect.width > bounded && bounded >= MIN_POPUP_WIDTH {
        rect.x = area.x + (area.width - bounded) / 2;
        rect.width = bounded;
    }
    rect
}

/// 权限参数内容在给定终端区域内实际可用的列数。与
/// `draw_permission_dialog` 共用同一矩形和边距计算，避免测试或
/// 预览再次把百分比误当成固定列数。边框 2 列与弹窗内边距
/// 2×POPUP_TEXT_PADDING 列必须先扣掉，预览行才不会贴框或右侧被裁。
#[cfg(test)]
pub(super) fn permission_argument_width(area: Rect) -> usize {
    centered_rect(84, 1, area)
        .width
        .saturating_sub(2) // 边框
        .saturating_sub(2 * modal_h_pad()) // 弹窗内边距
        .saturating_sub(4) as usize // 参数缩进/留白
}

/// Shared content-driven popup with a multi-row bottom bar. `footer_lines`
/// excludes the single separator blank; callers style their status/decision/
/// navigation lines. Pagination must use `body.height`, never a second budget.
pub(crate) struct ContentDialogLayout {
    pub(crate) outer: Rect,
    pub(crate) body: Rect,
    pub(crate) footer: Rect,
}

pub(crate) fn content_dialog_layout(
    percent_x: u16,
    content_lines: usize,
    footer_lines: usize,
    area: Rect,
) -> ContentDialogLayout {
    let height = content_dialog_height(
        content_lines.saturating_add(footer_lines.saturating_sub(1)),
        area,
    );
    let outer = centered_rect(percent_x, height, area);
    let inner = popup_block("").inner(outer);
    let mut footer_height = footer_lines.saturating_add(1).min(inner.height as usize) as u16;
    // 贴满高度预算时呼吸行会挤掉正文。至少留一行给可翻页内容。
    if content_lines > 0 && inner.height > 0 && footer_height >= inner.height {
        footer_height = inner.height - 1;
    }
    let visible = inner.height.saturating_sub(footer_height);
    ContentDialogLayout {
        outer,
        body: Rect::new(inner.x, inner.y, inner.width, visible),
        footer: Rect::new(inner.x, inner.y + visible, inner.width, footer_height),
    }
}

pub(crate) fn selectable_line(spans: Vec<Span<'static>>, selected: bool) -> Line<'static> {
    let mut line = selectable_row("", "", selected);
    line.spans.extend(spans);
    line
}
pub(crate) fn selectable_row(text: &str, query: &str, selected: bool) -> Line<'static> {
    selectable_label("", text, "", query, selected)
}
pub(crate) fn selectable_label(
    prefix: &str,
    text: &str,
    suffix: &str,
    query: &str,
    selected: bool,
) -> Line<'static> {
    let mut spans = vec![Span::raw(prefix.to_owned())];
    let p = theme::current();
    let mut marker = vec![Span::styled(
        if selected {
            glyphs::selection_bar()
        } else {
            " "
        },
        Style::default().fg(p.accent_brand),
    )];
    let mut plain = String::new();
    let matches =
        super::command_palette::fuzzy_match(text, query).map_or_else(Vec::new, |(_, hits)| hits);
    let mut hits = matches.into_iter().peekable();
    for (i, ch) in text.char_indices() {
        if hits.peek() == Some(&i) {
            if !plain.is_empty() {
                spans.push(Span::raw(std::mem::take(&mut plain)))
            }
            spans.push(Span::styled(
                ch.to_string(),
                Style::default()
                    .fg(p.fuzzy_accent)
                    .add_modifier(Modifier::BOLD),
            ));
            hits.next();
        } else {
            plain.push(ch)
        }
    }
    spans.push(Span::raw(plain));
    spans.push(Span::raw(suffix.to_owned()));
    marker.extend(spans);
    let line = Line::from(marker);
    if selected {
        line.style(p.selection())
    } else {
        line
    }
}

pub(crate) fn hover_selectable(
    lines: &mut [Line<'static>],
    inner: Rect,
    layout: &super::render::chrome::LayoutRects,
) {
    let point = layout.pointer;
    for (i, line) in lines.iter_mut().take(inner.height.into()).enumerate() {
        if line.spans.first().is_some_and(|s| {
            s.style.fg == Some(theme::current().accent_brand)
                && (s.content == " " || s.content == glyphs::selection_bar())
        }) {
            layout.hover_rows.borrow_mut().push(Rect::new(
                inner.x,
                inner.y + i as u16,
                inner.width,
                1,
            ));
            let padding = usize::from(inner.width).saturating_sub(line.width());
            line.spans.push(Span::raw(" ".repeat(padding)));
        }
    }
    let Some((_, y)) = point.filter(|p| inner.contains((*p).into())) else {
        return;
    };
    let Some(line) = lines.get_mut(usize::from(y - inner.y)) else {
        return;
    };
    let p = theme::current();
    if line
        .spans
        .first()
        .is_some_and(|s| s.content == " " && s.style.fg == Some(p.accent_brand))
    {
        line.style = line.style.bg(p.bg_hover);
    }
}

pub(crate) fn shortcut_footer(text: &str) -> Line<'static> {
    let mut spans = Vec::new();
    for part in text.split('·').map(str::trim) {
        if !spans.is_empty() {
            spans.push(Span::styled("  ·  ", theme::style(theme::Role::Faint)));
        }
        let (key, label) = part.split_once(' ').unwrap_or((part, ""));
        spans.push(Span::styled(
            key.to_owned(),
            theme::style(theme::Role::Bold),
        ));
        if !label.is_empty() {
            spans.push(Span::styled(
                format!(" {label}"),
                theme::style(theme::Role::Dim),
            ));
        }
    }
    Line::from(spans).centered()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// R1-F3（2026-10-18 返工）：显示层截断不得把 ZWJ emoji 组合字形劈开，
    /// 且截点宽度按整簇计量。乙方 R1 原反例：4 列预算足以容纳
    /// `a👩‍👩‍👧‍👦…`（1+2+1），旧实现逐 char 累加把簇拆成 `a👩‍…`。
    #[test]
    fn truncate_display_width_never_splits_grapheme_clusters() {
        let family = "a\u{1f469}\u{200d}\u{1f469}\u{200d}\u{1f467}\u{200d}\u{1f466}";
        assert_eq!(
            truncate_display_width(&format!("{family} tail"), 4),
            format!("{family}…")
        );
        // 组合附标（NFD é）是一个簇，不得在 e 与附标之间截断。
        assert_eq!(
            truncate_display_width("cafe\u{0301}inder", 5),
            "cafe\u{0301}…"
        );
        // 边界宽度：恰好 4 列的内容原样返回（无省略号）。
        assert_eq!(truncate_display_width("中中", 4), "中中");
        // 5 列预算保留两个整簇（4 列）+ 省略号；4 列预算保留一个整簇。
        assert_eq!(truncate_display_width("中中中中", 5), "中中…");
        assert_eq!(truncate_display_width("中中中中", 4), "中…");
    }

    #[test]
    fn picker_row_fills_width_and_leads_with_the_current_marker() {
        assert_eq!(
            UnicodeWidthStr::width("⧉"),
            1,
            "capability glyph must be width-1"
        );
        // VP-3 四轮定稿 + 2026-09-04 五轮微调（无数字列形态）：` ✓ 名称`
        // ——✓ 前一个空格（不顶左缘）、✓ 与名称间恰一个空格；未选中
        // 同列留空（名称仍起于固定第 3 列），整行占满内宽（导航背景
        // 条横贯）。
        let current = picker_row("short", true, 20);
        let other = picker_row("a much longer label", false, 20);
        assert_eq!(UnicodeWidthStr::width(current.as_str()), 20);
        assert_eq!(UnicodeWidthStr::width(other.as_str()), 20);
        assert!(
            current.starts_with(" ✓ short"),
            "one space, the marker, one space, then the body"
        );
        assert_eq!(current.chars().nth(3), Some('s'));
        assert!(
            other.starts_with("   a"),
            "the blank marker column keeps the name at its fixed column"
        );
        assert_eq!(other.chars().nth(3), Some('a'));
        // fit_display_width：截断 + 补白到恒定列宽。
        assert_eq!(fit_display_width("abc", 6), "abc   ");
        assert_eq!(
            UnicodeWidthStr::width(fit_display_width("abcdefg", 6).as_str()),
            6
        );
        assert!(fit_display_width("abcdefg", 6).ends_with('…'));
    }

    /// VP-3 四轮定稿（有数字列形态）：`✓` 锚定名称——居数字列之后、
    /// 名称之前（`1 ✓ 名称`）；未选中该列留空（`1   名称`），标记列
    /// 位置恒定；超宽整体省略号截断、仍占满内宽。删该列或回退行首
    /// 案 → 位置断言红。
    #[test]
    fn numbered_picker_row_anchors_the_marker_between_number_and_name() {
        let current = numbered_picker_row("1", "Custom", true, 20);
        let other = numbered_picker_row("2", "a much longer label here", false, 20);
        assert_eq!(UnicodeWidthStr::width(current.as_str()), 20);
        assert_eq!(UnicodeWidthStr::width(other.as_str()), 20);
        assert!(
            current.starts_with("1 ✓ "),
            "digit column, then the ✓ column"
        );
        assert!(
            other.starts_with("2   "),
            "the unselected marker column stays blank"
        );
        // "1 ✓ C"：名称起于固定第 5 字符位（✓ 是 3 字节，按字符取位）。
        assert_eq!(
            current.chars().nth(4),
            Some('C'),
            "the name starts at its fixed column"
        );
        // 标记列位置恒定：不随名称长度漂移。
        assert_eq!(other.chars().nth(2), Some(' '));
        let truncated =
            numbered_picker_row("3", "a very long name that overflows the row", true, 20);
        assert_eq!(UnicodeWidthStr::width(truncated.as_str()), 20);
        assert!(truncated.starts_with("3 ✓ "));
        assert!(truncated.contains('…'), "over-wide bodies truncate");
    }
    use ratatui::{Terminal, backend::TestBackend};

    /// CP-3（2026-09-02）判别：守卫几何——Clear 恰为 rect 左右各扩
    /// 1 列、纵向不扩。pre-fix（上下各扩 1 行的历史对称实现）本测试
    /// 的纵向腿红：框上/下紧邻行的底衬内容被清成空白。
    #[test]
    fn guard_clears_one_column_sideways_and_no_rows_vertically() {
        let mut terminal = Terminal::new(TestBackend::new(20, 8)).unwrap();
        terminal
            .draw(|frame| {
                // 铺底衬：全屏 'X' 模拟上一帧残留/底层 UI 内容。
                for y in 0..frame.area().height {
                    for x in 0..frame.area().width {
                        frame.buffer_mut()[(x, y)].set_char('X');
                    }
                }
                clear_popup_with_guards(frame, Rect::new(5, 2, 10, 4));
            })
            .unwrap();
        let buffer = terminal.backend().buffer();
        let symbol = |x: u16, y: u16| buffer[(x, y)].symbol().to_owned();
        // 纵向腿：框上/下紧邻行（y=1、y=6）整行保留底衬——上下不扩。
        for y in [1_u16, 6] {
            for x in 4..=15_u16 {
                assert_eq!(symbol(x, y), "X", "row {y} must keep its backing content");
            }
        }
        // 横向腿：框行（y=2..5）内左右各扩 1 列（x=4、x=15）被清空，
        // 再外一圈（x=3、x=16）保留。
        for y in 2..6_u16 {
            assert_eq!(symbol(3, y), "X");
            assert_eq!(symbol(4, y), " ", "left guard column must be cleared");
            for x in 5..15_u16 {
                assert_eq!(symbol(x, y), " ");
            }
            assert_eq!(symbol(15, y), " ", "right guard column must be cleared");
            assert_eq!(symbol(16, y), "X");
        }
    }

    #[test]
    fn popup_multirow_layout_keeps_content_footer_and_width_in_one_budget() {
        for area in [
            Rect::new(0, 0, 80, 24),
            Rect::new(0, 0, 40, 18),
            Rect::new(0, 0, 16, 6),
        ] {
            let layout = content_dialog_layout(84, 200, 3, area);
            let inner = popup_block("").inner(layout.outer);
            assert_eq!(layout.body.width as usize, popup_inner_width(84, area));
            assert_eq!(layout.body.height + layout.footer.height, inner.height);
            assert_eq!(layout.body.bottom(), layout.footer.y);
            assert_eq!(layout.footer.bottom(), inner.bottom());
            assert!(layout.outer.height <= popup_height_cap(area));
        }
        let area = Rect::new(0, 0, 80, 24);
        let short = content_dialog_layout(84, 4, 3, area);
        assert_eq!(
            short.body.height, 4,
            "short content is not padded to full height"
        );
        assert!(short.outer.height < popup_height_cap(area));
    }
}
