//! The Host owns defaults and project overrides. Runs retain only the frozen result.
use super::{ApplicationError, TrustedProjectApplication};
use crate::control_storage::{
    ControlError,
    prompts::{Custom, Project, PromptSettingsSnapshot},
};
use crate::plugins::services::{
    FrozenPrompts, PROJECT_INSTRUCTIONS, PromptEntry, PromptOrder, PromptRegistry,
};
use std::collections::BTreeSet;

fn error(key: &str) -> ApplicationError {
    ApplicationError::presented(crate::i18n::UiMessage::new(key))
}
fn storage_error(e: ControlError) -> ApplicationError {
    error(&e.0)
}

struct Policy {
    snapshot: PromptSettingsSnapshot,
    project: Project,
    disabled: BTreeSet<String>,
    custom: Vec<PromptEntry>,
}
impl Policy {
    fn new(snapshot: PromptSettingsSnapshot, root: &str) -> Self {
        let user = &snapshot.file.user;
        let project = snapshot
            .file
            .projects
            .get(root)
            .cloned()
            .unwrap_or_default();
        let mut disabled = user.disabled.clone();
        let mut custom = Vec::new();
        for (order, source, items) in [
            (PromptOrder::UserCustom, "user", &user.custom),
            (PromptOrder::ProjectCustom, "project", &project.custom),
        ] {
            for item in items {
                let entry = PromptEntry {
                    order,
                    owner: "custom".into(),
                    source: source.into(),
                    name: item.id.clone(),
                    system: item.text.clone(),
                    context: String::new(),
                };
                if !item.enabled {
                    disabled.insert(entry.id());
                }
                custom.push(entry);
            }
        }
        for (id, enabled) in &project.overrides {
            if *enabled {
                disabled.remove(id);
            } else {
                disabled.insert(id.clone());
            }
        }
        Self {
            snapshot,
            project,
            disabled,
            custom,
        }
    }
}

impl TrustedProjectApplication {
    fn prompt_policy(&self) -> Result<Policy, ApplicationError> {
        Ok(Policy::new(
            self.control.read_prompt_settings().map_err(storage_error)?,
            &self.canonical_root.to_string_lossy(),
        ))
    }
    pub(super) fn freeze_prompts(&self) -> Result<FrozenPrompts, ApplicationError> {
        let policy = self.prompt_policy()?;
        let frozen = self
            .prompts
            .snapshot_with_policy(&policy.disabled, &policy.custom);
        if !frozen.fits_header() {
            return Err(error("prompts.limit"));
        }
        Ok(frozen)
    }
}

mod actions;
mod view;
pub(crate) use actions::Save;
pub(crate) use view::PromptSettingsViewDto;
impl Policy {
    fn custom_item(&self, id: &str) -> Option<&Custom> {
        let (items, short) = if let Some(short) = id.strip_prefix("custom:user:") {
            (&self.snapshot.file.user.custom, short)
        } else {
            (&self.project.custom, id.strip_prefix("custom:project:")?)
        };
        items.iter().find(|item| item.id == short)
    }
    fn user_enabled(&self, id: &str) -> bool {
        self.custom_item(id).map_or_else(
            || !self.snapshot.file.user.disabled.contains(id),
            |item| item.enabled,
        )
    }
}
mod command;
pub(crate) use command::PromptCommand;

#[cfg(test)]
mod tests;
