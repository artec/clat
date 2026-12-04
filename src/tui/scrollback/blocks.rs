//! 工具卡的语义目标和命令输出截断。主标题仍由对话模型负责。
use serde_json::Value;

pub(in crate::tui) fn tool_target(tool: &str, arguments: &str) -> Option<String> {
    let value: Value = serde_json::from_str(arguments).ok()?;
    let keys: &[&str] = match tool {
        "read_file" | "list_files" | "list_dir" => &["path", "file", "directory"],
        "search" | "search_files" | "grep" => &["query", "pattern"],
        "edit_file" | "write_file" => &["path", "file"],
        "run_command" | "bash" => &["command", "cmd"],
        "web_search" | "web_fetch" | "fetch" => &["url", "query"],
        _ => &["name", "skill", "path", "query", "command", "url"],
    };
    let text = keys.iter().find_map(|key| json_str(&value, key))?;
    let text = text.trim();
    (!text.is_empty() && !text.starts_with('{')).then(|| text.to_owned())
}

fn json_str<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value.get(key)?.as_str().filter(|text| !text.is_empty())
}

/// 截断态保留头 2 行、一行省略、尾 3 行。五行以内原样返回。
pub(in crate::tui) fn execute_truncation(
    lines: &[String],
    hidden: impl Fn(usize) -> String,
) -> Vec<String> {
    if lines.len() <= 5 {
        return lines.to_vec();
    }
    let omitted = lines.len() - 5;
    let mut out = lines[..2].to_vec();
    out.push(hidden(omitted));
    out.extend(lines[lines.len() - 3..].iter().cloned());
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use clat_core::client_ports::presentation::{LocaleContext, UiMessage};

    #[test]
    fn tool_blocks_render_structured_summaries_and_execute_truncates_head_tail() {
        let read = tool_target(
            "read_file",
            r#"{"path":"src/tui/theme.rs","max_bytes":65536}"#,
        );
        let search = tool_target("search", r#"{"query":"ThemeMode"}"#);
        let edit = tool_target("edit_file", r#"{"path":"src/tui/render.rs"}"#);
        let run = tool_target("run_command", r#"{"command":"cargo test -p clat"}"#);
        for target in [&read, &search, &edit, &run] {
            let text = target.as_deref().unwrap();
            assert!(!text.contains('{'), "{text}");
            assert!(!text.contains("max_bytes"), "{text}");
        }
        assert_eq!(read.as_deref(), Some("src/tui/theme.rs"));
        assert_eq!(search.as_deref(), Some("ThemeMode"));
        assert_eq!(edit.as_deref(), Some("src/tui/render.rs"));
        assert_eq!(run.as_deref(), Some("cargo test -p clat"));
        let lines: Vec<String> = (1..=10).map(|n| format!("line {n}")).collect();
        let locale = LocaleContext::default();
        let shown = execute_truncation(&lines, |count| {
            locale.render(&UiMessage::new("tui.exec_lines_hidden").arg("count", count.to_string()))
        });
        assert_eq!(shown.len(), 6);
        assert_eq!(shown[0], "line 1");
        assert_eq!(shown[1], "line 2");
        assert!(shown[2].contains('5'), "{}", shown[2]);
        assert_eq!(
            &shown[3..],
            &["line 8".to_owned(), "line 9".into(), "line 10".into()]
        );
        assert!(!shown.iter().any(|row| row.contains("line 4")));
    }
}
