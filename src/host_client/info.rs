//! Read-only command surface hints for native clients. Execution still goes
//! through command.run and the host's authoritative command registry.
use super::HostClient;
use crate::command::{CommandGroup, CommandInfo};

impl HostClient {
    pub fn info_dialog_command(command: &str) -> Option<&'static str> {
        match command.trim() {
            "/help" => Some("/help"),
            "/mcp" => Some("/mcp"),
            _ if command.split_whitespace().next() == Some("/prompt") => Some("/prompt"),
            "/context" => Some("/context"),
            "/skill" | "/skills" => Some("/skill"),
            "/local-memory" | "/memory" => Some("/local-memory"),
            "/goal" => Some("/goal"),
            "/task" | "/task show" => Some("/task"),
            "/task check" => Some("/task check"),
            "/sub" | "/subagents" => Some("/sub"),
            "/ui-consents" => Some("/ui-consents"),
            _ if command.split_whitespace().next() == Some("/history") => Some("/history"),
            _ if command.split_whitespace().next() == Some("/jobs") => Some("/jobs"),
            _ if command.split_whitespace().next() == Some("/schedule") => Some("/schedule"),
            _ if command.split_whitespace().next() == Some("/capabilities") => {
                Some("/capabilities")
            }
            _ => None,
        }
    }

    /// Preserve read-only capability filters/detail ids; aliases of other views
    /// retain their existing canonical no-argument request.
    pub fn info_dialog_request(command: &str) -> Option<(&'static str, String)> {
        let title = Self::info_dialog_command(command)?;
        Some((
            title,
            if matches!(
                title,
                "/prompt" | "/capabilities" | "/history" | "/jobs" | "/schedule"
            ) {
                command.trim()
            } else {
                title
            }
            .to_owned(),
        ))
    }

    pub fn info_dialog_refreshable(command: &str) -> bool {
        Self::info_dialog_command(command) == Some("/mcp")
    }

    pub fn info_dialog_text(value: &serde_json::Value) -> Result<String, String> {
        if value["kind"] == "schedules" {
            return Ok(value["schedules"].to_string());
        }
        if value["kind"] == "jobs" {
            return Ok(value["jobs"].to_string());
        }
        if value["kind"] == "history" {
            return Ok(serde_json::to_string_pretty(&value["history"]).unwrap_or_default());
        }
        if value["kind"] == "context" {
            return super::context::display(&value["context"]);
        }
        value["message"]
            .as_str()
            .map(str::to_owned)
            .ok_or_else(|| "Host returned no displayable content".into())
    }

    /// Read-only rendering of retained host values; no request, refresh or writer.
    pub fn info_dialog_text_localized(
        value: &serde_json::Value,
        locale: crate::i18n::LocaleContext,
    ) -> Result<String, String> {
        if value["kind"] == "schedules" {
            return Ok(crate::scheduler::command::display(
                &value["schedules"],
                locale,
            ));
        }
        if value["kind"] == "jobs" {
            return Ok(crate::background_jobs::command::display(
                &value["jobs"],
                locale,
            ));
        }
        if value["kind"] == "history" {
            return Ok(super::history::display(&value["history"], locale));
        }
        if value["kind"] == "context" {
            return super::context::display_localized(&value["context"], locale);
        }
        if let Ok(parts) =
            serde_json::from_value::<Vec<crate::i18n::UiMessage>>(value["presentation"].clone())
            && !parts.is_empty()
        {
            return Ok(parts
                .iter()
                .map(|m| locale.render(m))
                .collect::<Vec<_>>()
                .join("\n\n"));
        }
        if let Ok(message) =
            serde_json::from_value::<crate::i18n::UiMessage>(value["presentation"].clone())
        {
            return Ok(locale.render(&message));
        }
        Self::info_dialog_text(value)
    }

    /// Extract the host-owned command catalog so terminal clients can combine
    /// it with frontend-local composer and keyboard help.
    pub fn help_commands(value: &serde_json::Value) -> Result<Option<Vec<CommandInfo>>, String> {
        if value["kind"] != "help" {
            return Ok(None);
        }
        let entries = value["commands"]
            .as_array()
            .ok_or_else(|| "Host returned malformed help content".to_owned())?;
        let mut commands = Vec::with_capacity(entries.len());
        for entry in entries {
            let name = entry["name"]
                .as_str()
                .filter(|name| !name.is_empty())
                .ok_or_else(|| "Host returned malformed help command name".to_owned())?;
            let description = entry["description"]
                .as_str()
                .ok_or_else(|| "Host returned malformed help description".to_owned())?;
            let aliases = entry["aliases"]
                .as_array()
                .ok_or_else(|| "Host returned malformed help aliases".to_owned())?
                .iter()
                .map(|alias| {
                    alias
                        .as_str()
                        .map(str::to_owned)
                        .ok_or_else(|| "Host returned malformed help alias".to_owned())
                })
                .collect::<Result<Vec<_>, _>>()?;
            let group = entry["group"]
                .as_str()
                .and_then(CommandGroup::from_wire)
                .ok_or_else(|| "Host returned malformed help group".to_owned())?;
            commands.push(CommandInfo {
                name: name.to_owned(),
                aliases,
                description: description.to_owned(),
                group,
            });
        }
        Ok(Some(commands))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_info_hints_never_intercept_argument_commands() {
        let edit = "/prompt disable builtin.project_instructions --user";
        assert_eq!(
            HostClient::info_dialog_request(edit),
            Some(("/prompt", edit.into()))
        );
        for command in [
            "/goal run",
            "/local-memory add text",
            "/skill invoke",
            "/sub on",
            "/unknown",
        ] {
            assert_eq!(HostClient::info_dialog_command(command), None);
        }
        for (command, canonical) in [
            (" /help ", "/help"),
            ("/skills", "/skill"),
            ("/memory", "/local-memory"),
            ("/subagents", "/sub"),
            ("/goal", "/goal"),
            ("/mcp", "/mcp"),
        ] {
            assert_eq!(HostClient::info_dialog_command(command), Some(canonical));
        }
    }

    #[test]
    fn structured_help_catalog_is_strict_and_frontend_neutral() {
        let value = serde_json::json!({
            "kind": "help",
            "commands": [{
                "name": "help",
                "aliases": ["h"],
                "description": "show help",
                "group": "meta"
            }],
            "message": "/help — show help"
        });
        let commands = HostClient::help_commands(&value).unwrap().unwrap();
        assert_eq!(commands.len(), 1);
        assert_eq!(commands[0].name, "help");
        assert_eq!(commands[0].aliases, ["h"]);
        assert_eq!(commands[0].group, CommandGroup::Meta);
        assert!(
            HostClient::help_commands(&serde_json::json!({"kind":"status"}))
                .unwrap()
                .is_none()
        );

        let malformed = serde_json::json!({
            "kind": "help",
            "commands": [{"name":"help","aliases":[],"description":"show","group":"alien"}]
        });
        assert!(HostClient::help_commands(&malformed).is_err());
    }
}

#[cfg(test)]
mod capability_tests {
    use super::*;
    #[test]
    fn ga3_attached_info_request_preserves_filters_and_detail_identity() {
        for command in [
            "/capabilities",
            r#"/capabilities {"source":"mcp","output":"table"}"#,
            r#"/capabilities {"id":"current-id","schema_offset":1024}"#,
        ] {
            let (title, request) = HostClient::info_dialog_request(command).unwrap();
            assert_eq!(title, "/capabilities");
            assert_eq!(request, command);
        }
        assert!(HostClient::info_dialog_request("/capabilities-other").is_none());
        assert_eq!(
            HostClient::info_dialog_request("/skills"),
            Some(("/skill", "/skill".into()))
        );
    }
}

#[cfg(test)]
mod presentation_tests {
    use super::*;
    use crate::i18n::{Locale, LocaleContext};
    use serde_json::json;
    #[test]
    fn missing_or_malformed_presentation_cannot_hide_original_host_content() {
        for presentation in [json!(null), json!({}), json!([]), json!([{"key":12}])] {
            let value = json!({"kind":"status","message":"original diagnostic {path}","presentation":presentation});
            for locale in [Locale::English, Locale::Simplified, Locale::Traditional] {
                assert_eq!(
                    HostClient::info_dialog_text_localized(&value, LocaleContext::new(locale))
                        .unwrap(),
                    "original diagnostic {path}"
                );
            }
        }
    }
}
