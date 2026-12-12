use super::{
    actions::{Action, Scope},
    *,
};
use crate::{
    command::{CommandError, CommandHandler, CommandOutcome},
    i18n::UiMessage,
};

pub(crate) struct PromptCommand;
impl CommandHandler for PromptCommand {
    fn run(
        &self,
        app: &mut TrustedProjectApplication,
        args: &str,
    ) -> Result<CommandOutcome, CommandError> {
        let fail = |e: ApplicationError| CommandError::presented(e.presentation());
        let current = app.prompt_settings().map_err(fail)?;
        let previous = current.summary.total_prompt_tokens;
        let words = args.split_whitespace().collect::<Vec<_>>();
        let (view, heading) = if words.is_empty() {
            (current, UiMessage::new("prompts.command_total"))
        } else {
            let (scope, action) = parse(&words)?;
            let next = app
                .save_prompts(Save {
                    scope,
                    action,
                    expected_revision: current.revision,
                })
                .map_err(fail)?;
            (
                next,
                UiMessage::new("prompts.command_changed").arg("before", previous),
            )
        };
        let mut parts = vec![heading.arg("total", view.summary.total_prompt_tokens)];
        for row in view.entries {
            let state = match (row.plugin_disabled, row.effective_enabled) {
                (true, _) => "prompts.unmounted",
                (_, true) => "prompts.on",
                (_, false) => "prompts.off",
            };
            let scope = match row.group {
                "readonly_dynamic" => "prompts.linked",
                "custom_project" => "prompts.project",
                _ if row.project_override.is_some() => "prompts.overridden",
                _ => "prompts.user",
            };
            let line = UiMessage::new("prompts.command_row")
                .arg("id", row.id)
                .arg("tokens", row.tokens)
                .arg_message("state", UiMessage::new(state))
                .arg_message("scope", UiMessage::new(scope));
            parts.push(if let Some(title) = row.title {
                line.arg("name", title)
            } else {
                line.arg_message(
                    "name",
                    UiMessage::new(row.title_key.as_deref().unwrap_or("prompts.title")),
                )
            });
        }
        Ok(CommandOutcome::ShowPrompts(parts))
    }
}
fn parse(words: &[&str]) -> Result<(Scope, Action), CommandError> {
    let invalid = || CommandError::presented(UiMessage::new("prompts.usage"));
    let [verb, id, flags @ ..] = words else {
        return Err(invalid());
    };
    let scope = match flags {
        [] | ["--project"] => Scope::Project,
        ["--user"] => Scope::User,
        _ => return Err(invalid()),
    };
    let id = (*id).into();
    let action = match *verb {
        "reset" if scope == Scope::Project => Action::ResetOverride { id },
        "enable" | "disable" => Action::SetEnabled {
            id,
            enabled: *verb == "enable",
        },
        _ => return Err(invalid()),
    };
    Ok((scope, action))
}
