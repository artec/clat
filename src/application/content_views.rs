//! Bounded, read-only command projections shared by terminal, exec and serve.

use super::{ApplicationError, TrustedProjectApplication};
use serde::{Deserialize, Serialize};

const MEMORY_OVERVIEW_ENTRIES: usize = 64;
const MEMORY_PREVIEW_BYTES: usize = 1024;

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct MemoryOverviewDto {
    pub entries: Vec<MemoryEntryDto>,
    pub omitted: usize,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct MemoryEntryDto {
    pub id: String,
    pub scope: String,
    pub revision: u64,
    pub stale: bool,
    pub source: String,
    pub digest: String,
    pub content: String,
    pub content_truncated: bool,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct GoalViewDto {
    pub goal: Option<crate::goal::GoalState>,
    pub armed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub running_elapsed_ms: Option<u64>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct SubagentStatusDto {
    pub enabled: bool,
}

impl TrustedProjectApplication {
    pub fn subagent_list(&self) -> Result<crate::subagent::SubagentListDto, ApplicationError> {
        let parent = self.current_session_id();
        let mut list = self
            .subagents
            .as_ref()
            .map_or_else(Default::default, |service| {
                service.snapshot(parent.as_ref())
            });
        if let Some(parent) = &parent {
            let history = self
                .sessions
                .subagent_history(parent)
                .map_err(|error| ApplicationError::new(error.to_string()))?;
            let live: std::collections::BTreeSet<_> = list
                .items
                .iter()
                .map(|item| item.session_id.as_str())
                .collect();
            let previous = history
                .into_iter()
                .filter(|item| !live.contains(item.session_id.as_str()))
                .collect::<Vec<_>>();
            list.items.extend(previous);
            list.items.sort_by(|a, b| {
                (a.started_at_ms, &a.session_id).cmp(&(b.started_at_ms, &b.session_id))
            });
        }
        Ok(list)
    }

    pub fn cancel_subagent(&self, child_session_id: &str) -> Result<bool, ApplicationError> {
        let Some(parent) = self.current_session_id() else {
            return Ok(false);
        };
        self.subagent_service()?
            .cancel_worker(&parent, child_session_id)
            .map_err(ApplicationError::new)
    }

    pub fn memory_overview(
        &self,
        scope: Option<crate::memory::MemoryScope>,
    ) -> Result<MemoryOverviewDto, ApplicationError> {
        Ok(MemoryOverviewDto::from_hits(
            self.memory_list(scope)?,
            false,
        ))
    }

    pub fn memory_detail(&self, id: &str) -> Result<MemoryOverviewDto, ApplicationError> {
        let hit = self
            .memory_get(id)?
            .ok_or_else(|| ApplicationError::new(format!("memory `{id}` not found")))?;
        Ok(MemoryOverviewDto::from_hits(vec![hit], true))
    }

    pub fn goal_overview(&self) -> Result<GoalViewDto, ApplicationError> {
        let (view, running_elapsed_ms) = if let Some(service) = &self.goal {
            service.timed_current().map_err(ApplicationError::new)?
        } else {
            (self.goal()?, None)
        };
        Ok(GoalViewDto {
            running_elapsed_ms,
            armed: view.as_ref().is_some_and(|view| view.armed),
            goal: view.map(|view| view.state),
        })
    }
}

impl MemoryOverviewDto {
    fn from_hits(hits: Vec<crate::memory::MemoryHit>, detail: bool) -> Self {
        let omitted = hits.len().saturating_sub(MEMORY_OVERVIEW_ENTRIES);
        let entries = hits
            .into_iter()
            .take(MEMORY_OVERVIEW_ENTRIES)
            .map(|hit| {
                let record = hit.record;
                let mut content = record.content;
                let content_truncated = !detail && content.len() > MEMORY_PREVIEW_BYTES;
                if content_truncated {
                    let mut end = MEMORY_PREVIEW_BYTES;
                    while !content.is_char_boundary(end) {
                        end -= 1;
                    }
                    content.truncate(end);
                }
                MemoryEntryDto {
                    id: record.id,
                    scope: record.scope.as_str().into(),
                    revision: record.revision,
                    stale: hit.stale,
                    source: record.source,
                    digest: record.digest,
                    content,
                    content_truncated,
                }
            })
            .collect();
        Self { entries, omitted }
    }

    /// Plain-text presentation of the same projection, without styling escapes.
    pub fn to_text(&self) -> String {
        if self.entries.is_empty() {
            return "No explicit memories.".into();
        }
        let mut blocks = vec![format!("Memories: {}", self.entries.len())];
        for entry in &self.entries {
            blocks.push(format!(
                "{} · {} · rev {}{}\nSource: {}\nDigest: {}\n\n{}{}",
                entry.id,
                entry.scope,
                entry.revision,
                if entry.stale { " · stale" } else { "" },
                entry.source,
                entry.digest,
                entry.content,
                if entry.content_truncated {
                    format!(
                        "\n[preview truncated; /local-memory show {} for full content]",
                        entry.id
                    )
                } else {
                    String::new()
                },
            ));
        }
        if self.omitted > 0 {
            blocks.push(format!(
                "{} more memories omitted; use /local-memory list project|user or /local-memory show <id>.",
                self.omitted
            ));
        }
        blocks.join("\n\n")
    }
}

impl GoalViewDto {
    pub fn to_text(&self) -> String {
        self.localized_text(crate::i18n::LocaleContext::new(
            crate::i18n::Locale::English,
        ))
    }
}

impl SubagentStatusDto {
    pub fn to_text(&self) -> String {
        self.localized_text(crate::i18n::LocaleContext::new(
            crate::i18n::Locale::English,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hit(content: String) -> crate::memory::MemoryHit {
        crate::memory::MemoryHit {
            record: crate::memory::MemoryRecord {
                id: "m1".into(),
                scope: crate::memory::MemoryScope::Project,
                revision: 2,
                content,
                source: "user".into(),
                digest: "sha256".into(),
                project_key: Some("private-storage-key".into()),
                source_digest: None,
                created_at: String::new(),
                updated_at: String::new(),
            },
            stale: true,
            score: 1,
            reason: "list".into(),
        }
    }

    #[test]
    fn pu_content_dto_goldens_are_explicit_read_only_projections() {
        let memory = MemoryOverviewDto::from_hits(vec![hit("first\nsecond".into())], false);
        assert_eq!(
            serde_json::to_string(&memory).unwrap(),
            r#"{"entries":[{"id":"m1","scope":"project","revision":2,"stale":true,"source":"user","digest":"sha256","content":"first\nsecond","content_truncated":false}],"omitted":0}"#
        );
        assert_eq!(
            serde_json::to_string(&GoalViewDto {
                goal: None,
                armed: false,
                running_elapsed_ms: None,
            })
            .unwrap(),
            r#"{"goal":null,"armed":false}"#
        );
        assert_eq!(
            serde_json::to_string(&SubagentStatusDto { enabled: true }).unwrap(),
            r#"{"enabled":true}"#
        );
        let state: crate::goal::GoalState = serde_json::from_value(serde_json::json!({
            "id":"g1", "objective":"first\nsecond", "acceptance":{"kind":"user"},
            "phase":"blocked", "revision":3, "roundsStarted":1, "failures":1,
            "tokensUsed":20, "elapsedMs":100, "limits":{"maxRounds":2,"maxTokens":64,"maxTimeSecs":8,"maxFailures":2},
            "createdAt":1,"updatedAt":2,"blockedReason":{"code":"missing","message":"need input"},"lastResult":"checked"
        })).unwrap();
        let goal = GoalViewDto {
            goal: Some(state),
            armed: false,
            running_elapsed_ms: None,
        };
        assert_eq!(
            serde_json::to_string(&goal).unwrap(),
            r#"{"goal":{"id":"g1","objective":"first\nsecond","acceptance":{"kind":"user"},"phase":"blocked","revision":3,"roundsStarted":1,"failures":1,"tokensUsed":20,"elapsedMs":100,"limits":{"maxRounds":2,"maxTokens":64,"maxTimeSecs":8,"maxFailures":2},"createdAt":1,"updatedAt":2,"blockedReason":{"code":"missing","message":"need input"},"lastResult":"checked"},"armed":false}"#
        );
        for expected in [
            "blocked",
            "disarmed",
            "first\nsecond",
            "Rounds: 1",
            "Tokens: 20",
            "Elapsed: 100 ms",
            "need input",
            "checked",
        ] {
            assert!(goal.to_text().contains(expected), "{expected}");
        }
    }

    #[test]
    fn pu_memory_projection_bounds_previews_and_reports_omissions_without_losing_detail() {
        let content = "界".repeat(1024);
        let hits = vec![hit(content.clone()); 65];
        let view = MemoryOverviewDto::from_hits(hits, false);
        assert_eq!(view.entries.len(), 64);
        assert_eq!(view.omitted, 1);
        assert!(
            view.entries
                .iter()
                .all(|entry| entry.content.len() <= 1024 && entry.content_truncated)
        );
        assert!(view.to_text().contains("preview truncated"));
        assert!(view.to_text().contains("1 more memories omitted"));
        let detail = MemoryOverviewDto::from_hits(vec![hit(content.clone())], true);
        assert_eq!(detail.entries[0].content, content);
        assert!(!detail.entries[0].content_truncated);
    }
}
