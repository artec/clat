//! Shared presentation preferences for native clients of the same local profile.
use super::{load_ui_preferences, preferences::merge_ui_preferences};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::Path;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ProcessView {
    #[default]
    Summaries,
    Expanded,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SharedUiSettings {
    pub auto_check: bool,
    pub show_message_time: bool,
    pub process_view: Option<ProcessView>,
}

impl Default for SharedUiSettings {
    fn default() -> Self {
        Self {
            auto_check: true,
            show_message_time: true,
            process_view: None,
        }
    }
}

#[derive(Clone, Copy, Deserialize)]
#[serde(tag = "key", content = "value", rename_all = "camelCase")]
pub enum SharedUiEdit {
    AutoCheck(bool),
    ShowMessageTime(bool),
    ProcessView(ProcessView),
}

impl SharedUiSettings {
    pub fn load(path: &Path) -> Result<Self, String> {
        load_ui_preferences(path).map(Self::from_value)
    }

    fn from_value(data: Value) -> Self {
        Self {
            auto_check: data["autoCheck"].as_bool().unwrap_or(true),
            show_message_time: data["showMessageTime"].as_bool().unwrap_or(true),
            process_view: serde_json::from_value(data["processView"].clone()).ok(),
        }
    }

    pub fn save(path: &Path, edit: SharedUiEdit) -> Result<Self, String> {
        let patch = match edit {
            SharedUiEdit::AutoCheck(value) => json!({"autoCheck":value}),
            SharedUiEdit::ShowMessageTime(value) => json!({"showMessageTime":value}),
            SharedUiEdit::ProcessView(value) => json!({"processView":value}),
        };
        merge_ui_preferences(path, &patch).map(Self::from_value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shared_ui_settings_merge_concurrent_edits_and_keep_migration_fallback() {
        let dir = std::env::temp_dir().join(format!("clat-ui-settings-{}", uuid::Uuid::new_v4()));
        let path = dir.join("preferences.json");
        merge_ui_preferences(&path, &json!({"language":"zh-Hans","autoCheck":false})).unwrap();
        let before = SharedUiSettings::load(&path).unwrap();
        assert_eq!(before.process_view, None);
        assert!(before.show_message_time);
        assert!(!before.auto_check);

        std::thread::scope(|scope| {
            scope.spawn(|| {
                SharedUiSettings::save(&path, SharedUiEdit::ShowMessageTime(false)).unwrap()
            });
            scope.spawn(|| {
                SharedUiSettings::save(&path, SharedUiEdit::ProcessView(ProcessView::Expanded))
                    .unwrap()
            });
        });
        let reopened = SharedUiSettings::load(&path).unwrap();
        assert_eq!(reopened.process_view, Some(ProcessView::Expanded));
        assert!(!reopened.show_message_time);
        assert!(!reopened.auto_check);
        assert_eq!(load_ui_preferences(&path).unwrap()["language"], "zh-Hans");
        std::fs::remove_dir_all(dir).unwrap();
    }
}
