//! Question option presentation only; selected wire labels remain unchanged.
use super::*;

/// 渲染全部选项行并返回当前选中选项（若命中）的行区间 `[start, end)`，
/// 供提问视口在高度受限时始终将当前可提交选项保持在可见范围内。
pub(super) fn option_lines_with_selection_range(
    question: &crate::interaction::AskQuestion,
    selection: usize,
    width: usize,
    locale: LocaleContext,
    checked: Option<&std::collections::BTreeSet<usize>>,
) -> (Vec<Line<'static>>, Option<(usize, usize)>) {
    let mut lines = Vec::new();
    let mut selected_range = None;
    for (index, option) in question.options.iter().enumerate() {
        let start = lines.len();
        let selected = index == selection;
        let marker = if selected {
            glyphs::choose("▏ ", "│ ")
        } else {
            "  "
        };
        let mut spans = vec![Span::styled(
            marker,
            theme::style(if selected {
                theme::Role::Selected
            } else {
                theme::Role::Faint
            }),
        )];
        if let Some(checked) = checked {
            spans.push(Span::raw(if checked.contains(&index) {
                "[x] "
            } else {
                "[ ] "
            }));
        }
        spans.push(if selected {
            Span::styled(
                question.option_text(index, locale),
                theme::style(theme::Role::Selected),
            )
        } else {
            Span::raw(question.option_text(index, locale))
        });
        let row = Line::from(spans);
        lines.push(if selected {
            row.style(theme::current().selection())
        } else {
            row
        });
        if let Some(description) = &option.description {
            let indent = if checked.is_some() { "       " } else { "   " };
            for wrapped in wrap_text(description, width.saturating_sub(indent.len())) {
                lines.push(Line::from(Span::styled(
                    format!("{indent}{wrapped}"),
                    theme::style(theme::Role::Faint),
                )));
            }
        }
        if selected {
            selected_range = Some((start, lines.len()));
        }
    }
    (lines, selected_range)
}
