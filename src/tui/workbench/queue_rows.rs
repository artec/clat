use super::*;
use crate::dsh::queue::{Item, Operation, Placement};

#[derive(Clone)]
pub(super) enum Row {
    Pending(clat_core::client_ports::input::PendingInputView),
    Dsh(Item),
}

impl Row {
    pub(super) fn id(&self) -> &str {
        match self {
            Self::Pending(item) => &item.id,
            Self::Dsh(item) => &item.id,
        }
    }

    pub(super) fn can_steer(&self) -> bool {
        match self {
            Self::Dsh(item) => item.placement == Placement::NextTurn,
            Self::Pending(item) => {
                item.phase == "queued"
                    && item.placement == clat_core::client_ports::input::InputPlacement::NextTurn
            }
        }
    }

    pub(super) fn preview(&self, locale: LocaleContext) -> String {
        let item = match self {
            Self::Pending(item) => return host_preview(item, locale),
            Self::Dsh(item) => item,
        };
        let mut rows = vec![
            locale
                .text(match item.placement {
                    Placement::NextTurn => "tui.dsh_queue_next_turn",
                    Placement::NextStep => "tui.dsh_queue_next_step",
                })
                .to_owned(),
        ];
        rows.extend(item.content.iter().filter_map(|part| {
            match part["type"].as_str()? {
                "text" => part["text"].as_str().map(str::to_owned),
                _ => Some(
                    part["name"]
                        .as_str()
                        .unwrap_or_else(|| locale.text("tui.dsh_queue_attachments"))
                        .to_owned(),
                ),
            }
        }));
        rows.join("  ")
    }
}

impl App {
    pub(super) fn promote_selected_dsh_queue_item(&mut self) -> bool {
        let Some(row) = self
            .workbench
            .as_ref()
            .filter(|view| view.view == View::QueueDetail)
            .and_then(|view| view.queue.get(view.selection))
        else {
            return false;
        };
        if !self.running || !row.can_steer() {
            return false;
        }
        if let Row::Pending(item) = row {
            let item = item.clone();
            self.change_pending_queue_item(&item, "interject", None);
            return true;
        }
        self.send_dsh_queue(Operation::Promote {
            id: row.id().to_owned(),
        });
        true
    }
}

fn host_preview(
    item: &clat_core::client_ports::input::PendingInputView,
    locale: LocaleContext,
) -> String {
    use clat_core::client_ports::input::InputPlacement;
    let placement = match item.placement {
        InputPlacement::NextTurn => "tui.dsh_queue_next_turn",
        InputPlacement::NextStep => "tui.dsh_queue_next_step",
    };
    let mut parts = vec![locale.text(placement).to_owned(), item.text.clone()];
    for image in &item.images {
        parts.push(
            image
                .display_name
                .clone()
                .unwrap_or_else(|| locale.text("input.image").to_owned()),
        );
    }
    if item.images.is_empty() && !item.draft.uploads.is_empty() {
        parts.push(locale.text("tui.dsh_queue_attachments").to_owned());
    }
    parts.extend(
        item.draft
            .references
            .iter()
            .filter_map(|part| part["path"].as_str().map(str::to_owned)),
    );
    parts.extend(
        item.draft
            .session_shares
            .iter()
            .map(|share| share.reference.session.clone()),
    );
    parts.join("  ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn workbench_host_queue_preview_keeps_placement_and_attachment_identity() {
        let entry = serde_json::json!({
            "id": "message-id", "phase": "queued", "version": 4, "placement": "next-turn",
            "prioritized": false, "text": "compare these", "images": [],
            "draft": {"references":[{"path":"src/lib.rs"}],"uploads":[]}
        });
        let item = Row::Pending(serde_json::from_value(entry).unwrap());
        let locale = LocaleContext::new(clat_core::client_ports::presentation::Locale::English);
        assert_eq!(item.id(), "message-id");
        assert!(item.can_steer());
        let preview = item.preview(locale);
        assert!(preview.contains("compare these"));
        assert!(preview.contains("src/lib.rs"));
        assert!(preview.contains(locale.text("tui.dsh_queue_next_turn")));
    }
}
