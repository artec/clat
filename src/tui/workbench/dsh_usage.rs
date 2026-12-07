use super::*;

impl App {
    pub(super) fn dsh_usage_lines(&self) -> Vec<Line<'static>> {
        let mut rows = Vec::new();
        if let Some((current, window)) = self.dsh_context() {
            rows.push(Line::from(
                self.locale.render(
                    &UiMessage::new("tui.context_value")
                        .arg("current", format_tokens(current))
                        .arg("window", format_tokens(window)),
                ),
            ));
        }
        self.append_dsh_usage(
            &mut rows,
            "tokenUsage",
            "tui.dsh_usage_total",
            &[
                ("uncachedInputTokens", "tui.dsh_usage_uncached"),
                ("cacheReadTokens", "tui.dsh_usage_cache_read"),
                ("cacheWriteTokens", "tui.dsh_usage_cache_write"),
                ("outputTokens", "tui.dsh_usage_output"),
            ],
        );
        self.append_dsh_usage(
            &mut rows,
            "contextBreakdown",
            "tui.dsh_usage_estimate",
            &[
                ("systemTokens", "tui.dsh_usage_system"),
                ("toolsTokens", "tui.tools"),
                ("messageTokens", "tui.dsh_usage_messages"),
            ],
        );
        if let Some(account) = self.dsh_usage_account_summary() {
            rows.push(Line::default());
            rows.push(Line::from(account));
        }
        rows.push(Line::from(self.locale.text("tui.dsh_usage_account_hint")));
        rows
    }

    fn append_dsh_usage(
        &self,
        rows: &mut Vec<Line<'static>>,
        projection: &str,
        heading: &str,
        fields: &[(&str, &str)],
    ) {
        let Some(values) = self
            .dsh_projection(projection)
            .filter(|value| value.is_object())
        else {
            return;
        };
        if !rows.is_empty() {
            rows.push(Line::default());
        }
        rows.push(Line::styled(
            self.locale.text(heading),
            theme::style(theme::Role::Bold),
        ));
        for (field, label) in fields {
            if let Some(count) = values[*field].as_u64() {
                rows.push(Line::from(format!(
                    "{}  {}",
                    self.locale.text(label),
                    count
                )));
            }
        }
    }
}
