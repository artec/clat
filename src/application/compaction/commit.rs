//! The only idle compaction transaction: snapshot, summarize, validate, durable publish.
use super::*;
use crate::tool::ToolDefinition;
use std::sync::atomic::{AtomicU32, Ordering};

pub(in crate::application) struct IdleCompaction<'a> {
    pub sessions: &'a SessionService,
    pub subscribers: &'a Arc<Mutex<Vec<std::sync::mpsc::Sender<ApplicationEvent>>>>,
    pub journal: &'a dyn RunJournal,
    pub compactor: &'a dyn HistoryCompactor,
    pub config: &'a ModelConfig,
    pub credentials: &'a ProviderCredentials,
    pub cancel: &'a CancelToken,
    pub turn: u64,
    pub instructions: String,
    pub tail_tokens: u64,
    pub definitions: Vec<ToolDefinition>,
    pub intent: CompactionIntent,
    /// INV-CP2：连续失败计数——闲置路径失败递增、成功清零。
    pub automatic_summary_failures: Option<&'a AtomicU32>,
}
impl IdleCompaction<'_> {
    pub fn execute(&self) -> Result<CompactReport, PresentedText> {
        self.journal.flush()?;
        self.sessions
            .sync_active()
            .map_err(|error| error.to_string())?;
        let session = self.sessions.active_id();
        let revision = self.journal.committed_seq();
        let nodes = self.nodes()?;
        let outcome = self.summarize(&nodes)?;
        let result = self.publish(session, revision, &nodes, &outcome);
        match &result {
            Ok(report) if report.shadowed_count > 0 => {
                if let Some(failures) = self.automatic_summary_failures {
                    failures.store(0, Ordering::Relaxed);
                }
            }
            Err(reason) => {
                if let Some(failures) = self.automatic_summary_failures
                    && (outcome.attempted || outcome.summary.is_some())
                {
                    failures.fetch_add(1, Ordering::Relaxed);
                }
                super::record_failed_attempt(self.journal, self.turn, &outcome, &reason.raw)?;
            }
            Ok(_) => {}
        }
        result
    }
    fn summarize(&self, nodes: &[CompactionNode]) -> Result<CompactionOutcome, String> {
        Ok(self.compactor.compact(CompactionRequest {
            config: self.config,
            credentials: self.credentials,
            nodes,
            measured_input: Some(
                self.sessions
                    .measure_request(
                        self.config,
                        Some(&self.instructions),
                        &nodes
                            .iter()
                            .map(|node| node.item.clone())
                            .collect::<Vec<_>>(),
                        &self.definitions,
                        self.tail_tokens,
                    )
                    .input,
            ),
            workflow_kind: &|seq| self.sessions.workflow_kind(seq),
            protected_boundaries: self
                .sessions
                .compaction_boundaries()
                .map_err(|error| error.to_string())?,
            active_checkpoints: None,
            active_protected_floor: None,
            protected_head: self.sessions.last_system_head().map(|(seq, _)| seq),
            spend_ledger: None,
            instructions: self.instructions.clone(),
            tool_definitions: self.definitions.clone(),
            intent: self.intent,
            cancel: self.cancel.clone(),
        }))
    }
    fn publish(
        &self,
        session: Option<crate::SessionId>,
        revision: Option<u64>,
        nodes: &[CompactionNode],
        outcome: &CompactionOutcome,
    ) -> Result<CompactReport, PresentedText> {
        if self.cancel.is_cancelled() {
            return Err(UiMessage::new("compaction.cancelled").into());
        }
        if outcome.summary.is_none() && outcome.degraded.is_none() {
            return Ok(CompactReport {
                shadowed_count: 0,
                degraded: None,
            });
        }
        let summary = outcome.summary.as_deref().ok_or_else(|| {
            outcome
                .degraded
                .clone()
                .unwrap_or_else(|| "nothing to compact".into())
        })?;
        if session != self.sessions.active_id() || nodes != self.nodes()?.as_slice() {
            return Err("session changed during context maintenance".into());
        }
        let end = outcome
            .shadowed_start
            .checked_add(outcome.shadowed_count)
            .ok_or("compaction range overflow")?;
        let plan = crate::plugins::CompactionPlan::new_for_config(
            nodes,
            outcome.shadowed_start..end,
            self.config,
            !self.definitions.is_empty(),
        )?;
        let candidate = source_candidate(self.sessions, &plan, summary, &self.definitions)?;
        let shadowed = candidate.shadowed();
        if self
            .sessions
            .last_system_head()
            .is_some_and(|(head, _)| shadowed.iter().any(|node| node.seq == head))
        {
            return Err("compaction would shadow the protected system head".into());
        }
        let committed = write_compaction_events(
            self.journal,
            shadowed,
            candidate.checkpoint(),
            outcome,
            self.config,
            self.turn,
            revision,
        )?;
        self.sessions
            .sync_active()
            .map_err(|error| error.to_string())?;
        committed.notify(session, self.subscribers);
        Ok(CompactReport {
            shadowed_count: plan.range().len(),
            degraded: outcome.degraded.clone(),
        })
    }
    fn nodes(&self) -> Result<Vec<CompactionNode>, String> {
        self.sessions
            .compaction_nodes()
            .map(|nodes| {
                nodes
                    .into_iter()
                    .map(|(seq, item, checkpoint)| CompactionNode {
                        seq,
                        item,
                        checkpoint,
                    })
                    .collect()
            })
            .map_err(|error| error.to_string())
    }
}

impl TrustedProjectApplication {
    pub(super) fn compaction_inputs(
        &self,
        config: &ModelConfig,
    ) -> Result<(String, Vec<ToolDefinition>, u64), ApplicationError> {
        let prompts = self.freeze_prompts()?;
        let snapshot = if prompts.project_instructions {
            self.dynamic_instructions
                .snapshot()
                .map_err(ApplicationError::new)?
        } else {
            None
        };
        let context = self.run_context_snapshot(
            config,
            self.skills_snapshot()?,
            None,
            crate::memory::MemoryInjection::default(),
            (
                self.goal_port()
                    .injection()
                    .map_err(ApplicationError::new)?,
                self.task_port()
                    .injection()
                    .map_err(ApplicationError::new)?,
            ),
            prompts,
        );
        let runtime_snapshot = context.runtime_context.snapshot(snapshot);
        let options = crate::ModelOptions {
            request_prefix: runtime_snapshot.request_prefix(),
            request_tail: runtime_snapshot.request_tail(None),
            ..Default::default()
        };
        Ok((
            context.instructions.with_goal,
            context.tool_definitions.to_vec(),
            options.request_overhead_tokens(),
        ))
    }
}
