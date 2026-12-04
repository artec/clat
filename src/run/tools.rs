//! A single serial tool call owns authorization, execution and result publication.
use super::state::EvidenceDecision;
use super::*;
use crate::tool::{Tool, ToolCall, ToolDefinition};
use std::sync::Arc;
impl Run<'_> {
    pub(super) fn tool_step(
        &self,
        call: ToolCall,
        remaining: &[ToolCall],
        text: &str,
        state: &mut StepState,
        events: &mut dyn EventSink,
    ) -> Result<Option<RunOutput>, RunError> {
        state.items.push(ModelItem::ToolCall(call.clone()));
        events.emit(RunEvent::ToolRequested { call: call.clone() });
        let Some(tool) = self.authorized_tool(&call, state, events)? else {
            return Ok(None);
        };
        events.emit(RunEvent::ToolStarted {
            call_id: call.id.clone(),
            tool: call.name.clone(),
        });
        let invocation = match self.tool_pipeline {
            Some(pipeline) => pipeline.execute(&ToolInvocation {
                call_id: Some(&call.id),
                tool: tool.as_ref(),
                arguments: &call.arguments,
                project: self.project,
                cancel: &self.cancel,
            }),
            None => tool.invoke(&call.arguments, self.project, &self.cancel),
        };
        if let Err(error) = &invocation
            && error.is_fatal()
        {
            return Err(state.fail(events, &self.steering, error.to_string()));
        }
        if self.cancel.is_cancelled() {
            return Ok(Some(state.cancel(events, &self.steering, text.to_owned())));
        }
        let (output, is_error) = match invocation {
            Ok(output) => (output, false),
            Err(error) => (tool.error_output(&error), true),
        };
        let approved = call.name == "exit_plan_mode"
            && !is_error
            && output.get("approved").and_then(serde_json::Value::as_bool) == Some(true);
        let boundary = !is_error && tool.ends_run(&output);
        let (result, evidence) =
            Self::result_with_evidence(state, call, tool.as_ref(), output, is_error);
        self.publish_result(state, result, events);
        if approved || boundary {
            return Ok(Some(
                self.finish_tool_boundary(state, events, text, remaining, approved),
            ));
        }
        if evidence == EvidenceDecision::Stalled {
            return Err(self.fail_stalled(state, events));
        }
        Ok(None)
    }
    fn result_with_evidence(
        state: &mut StepState,
        call: ToolCall,
        tool: &dyn Tool,
        output: serde_json::Value,
        is_error: bool,
    ) -> (ToolResult, EvidenceDecision) {
        let evidence = state.repeat.observe(
            &call.name,
            &call.arguments,
            &output,
            tool.definition().effect,
        );
        // Tool-owned multimodal projection sees the genuine result, not
        // CLAT's model-facing correction annotation.
        let blocks = if is_error {
            Vec::new()
        } else {
            tool.result_blocks(&output)
        };
        let output = Self::with_evidence_feedback(output, &evidence);
        (
            ToolResult {
                blocks,
                image_parts: Vec::new(),
                call_id: call.id,
                tool_name: call.name,
                output,
                is_error,
            },
            evidence,
        )
    }
    fn with_evidence_feedback(
        mut output: serde_json::Value,
        evidence: &EvidenceDecision,
    ) -> serde_json::Value {
        let (code, message) = match evidence {
            EvidenceDecision::Correct => (
                "NO_NEW_EVIDENCE",
                "This read-only observation adds no new evidence compared with this run's prior results. Do not repeat the same search or read. Use existing evidence, choose a genuinely different approach, or explain what blocks progress.",
            ),
            EvidenceDecision::Advise => (
                "REVIEW_SHELL_PROBES",
                "Review the shell evidence already collected before running more inspections. If evidence is still missing, target the specific file, range, or fact you need.",
            ),
            EvidenceDecision::Quiet => (
                "QUIET_COMMAND_POLL",
                "This command is still running and this poll added no output. Waiting longer is fine when the command needs the time. If you already have enough to answer, stop polling and answer. Do not start another copy of the same command.",
            ),
            _ => return output,
        };
        let correction = serde_json::json!({"code":code, "message":message});
        if let Some(object) = output.as_object_mut() {
            object.insert("clat_runtime_feedback".into(), correction);
            output
        } else {
            serde_json::json!({"result": output, "clat_runtime_feedback": correction})
        }
    }

    fn fail_stalled(&self, state: &mut StepState, events: &mut dyn EventSink) -> RunError {
        state.fail(
            events,
            &self.steering,
            crate::i18n::UiMessage::new("run.error_no_progress").english(),
        )
    }
    fn finish_tool_boundary(
        &self,
        state: &mut StepState,
        events: &mut dyn EventSink,
        text: &str,
        remaining: &[ToolCall],
        approved: bool,
    ) -> RunOutput {
        for call in remaining {
            state.items.push(ModelItem::ToolCall(call.clone()));
            self.publish_result(state, ToolResult {
                call_id: call.id.clone(), tool_name: call.name.clone(),
                output: serde_json::json!({"code":"WORKFLOW_BOUNDARY","error":"Not executed: a confirmed workflow transition ended this run before this call."}),
                is_error: true, blocks: Vec::new(), image_parts: Vec::new(),
            }, events);
        }
        self.steering.seal();
        let text = if approved && text.trim().is_empty() {
            "Plan approved. Implementation is enabled for the next run."
        } else {
            text
        };
        state.complete(events, text.to_owned())
    }
    fn authorized_tool(
        &self,
        call: &ToolCall,
        state: &mut StepState,
        events: &mut dyn EventSink,
    ) -> Result<Option<Arc<dyn Tool>>, RunError> {
        let tool = self.tools.get(&call.name).ok_or_else(|| {
            state.fail(
                events,
                &self.steering,
                format!("unknown tool `{}`", call.name),
            )
        })?;
        let definition = tool.definition();
        if !self.check_access(call, &definition, state, events)? {
            return Ok(None);
        }
        let (tool, decision) = match self.prepare_checked_tool(tool.clone(), &definition, call) {
            Ok(prepared) => prepared,
            Err(error) => {
                self.publish_preparation_error(call, tool.error_output(&error), events, state)?;
                return Ok(None);
            }
        };
        events.emit(RunEvent::PermissionChecked {
            tool: definition.name.clone(),
            decision: decision.clone(),
        });
        match decision {
            PermissionDecision::Allow => Ok(Some(tool)),
            PermissionDecision::Ask { reason } => Err(state.fail(
                events,
                &self.steering,
                format!(
                    "permission required for tool `{}`: {reason}",
                    definition.name
                ),
            )),
            PermissionDecision::Deny { reason } | PermissionDecision::Unavailable { reason } => {
                self.publish_denied(
                    call,
                    format!("permission denied for tool `{}`: {reason}", definition.name),
                    reason,
                    state,
                    events,
                )?;
                Ok(None)
            }
        }
    }
    fn publish_preparation_error(
        &self,
        call: &ToolCall,
        output: serde_json::Value,
        events: &mut dyn EventSink,
        state: &mut StepState,
    ) -> Result<(), RunError> {
        events.emit(RunEvent::PermissionChecked {
            tool: call.name.clone(),
            decision: PermissionDecision::Deny {
                reason: output["error"].as_str().unwrap_or_default().to_owned(),
            },
        });
        events.emit(RunEvent::ToolStarted {
            call_id: call.id.clone(),
            tool: call.name.clone(),
        });
        // A preparation failure did not execute the requested action.
        let evidence = state.repeat.observe(
            &call.name,
            &call.arguments,
            &output,
            crate::ToolEffect::Pure,
        );
        let output = Self::with_evidence_feedback(output, &evidence);
        self.publish_result(
            state,
            ToolResult {
                call_id: call.id.clone(),
                tool_name: call.name.clone(),
                output,
                is_error: true,
                blocks: Vec::new(),
                image_parts: Vec::new(),
            },
            events,
        );
        if evidence == EvidenceDecision::Stalled {
            return Err(self.fail_stalled(state, events));
        }
        Ok(())
    }
    fn check_access(
        &self,
        call: &ToolCall,
        definition: &ToolDefinition,
        state: &mut StepState,
        events: &mut dyn EventSink,
    ) -> Result<bool, RunError> {
        let denied = if !self.tool_access.allows(definition) {
            let reason = self.tool_access.denial_reason(definition).to_owned();
            Some((reason.clone(), reason))
        } else if self.tool_definitions.as_ref().is_some_and(|definitions| {
            !definitions
                .iter()
                .any(|published| published.name == definition.name)
        }) {
            let reason = "tool is not part of this run's frozen catalog";
            Some((reason.to_owned(), reason.to_owned()))
        } else {
            self.tool_access
                .validate_call(definition, &call.arguments)
                .err()
                .map(|reason| {
                    (
                        reason.to_owned(),
                        "read-only subagent path fence".to_owned(),
                    )
                })
        };
        if let Some((message, reason)) = denied {
            events.emit(RunEvent::PermissionChecked {
                tool: definition.name.clone(),
                decision: PermissionDecision::Deny {
                    reason: message.clone(),
                },
            });
            self.publish_denied(call, message, reason, state, events)?;
            return Ok(false);
        }
        Ok(true)
    }
    fn publish_denied(
        &self,
        call: &ToolCall,
        message: String,
        reason: String,
        state: &mut StepState,
        events: &mut dyn EventSink,
    ) -> Result<(), RunError> {
        // CI-43145218708 修复（2026-11-12）：原形态在非 macOS 分支持有
        // 字面量 `None` 再共享 `unwrap_or_else`，`clippy::
        // unnecessary_literal_unwrap` 在 Linux/Windows 编译面报错（本地
        // macOS clippy 与 CI 的 xwin 面之外不可见）。拆成各平台直接
        // 构造，语义不变。
        #[cfg(any(target_os = "macos", windows))]
        let output =
            crate::native_tools::ui::denied_output(&call.name, self.tool_access.is_plan_mode())
                .unwrap_or_else(|| serde_json::json!({"error": message}));
        #[cfg(not(any(target_os = "macos", windows)))]
        let output = serde_json::json!({"error": message});
        // Denied calls never ran: a repeated denial is not useful new evidence.
        let evidence = state.repeat.observe(
            &call.name,
            &call.arguments,
            &output,
            crate::ToolEffect::Pure,
        );
        let output = Self::with_evidence_feedback(output, &evidence);
        let mut result = ToolResult {
            blocks: Vec::new(),
            image_parts: Vec::new(),
            call_id: call.id.clone(),
            tool_name: call.name.clone(),
            output,
            is_error: true,
        };
        if let Some(pipeline) = self.tool_pipeline {
            pipeline.transform_result(&mut result);
        }
        state.items.push(ModelItem::ToolResult(result));
        events.emit(RunEvent::PermissionDenied {
            tool: call.name.clone(),
            reason,
        });
        if evidence == EvidenceDecision::Stalled {
            return Err(self.fail_stalled(state, events));
        }
        Ok(())
    }
    fn publish_result(
        &self,
        state: &mut StepState,
        mut result: ToolResult,
        events: &mut dyn EventSink,
    ) {
        if let Some(pipeline) = self.tool_pipeline {
            pipeline.transform_result(&mut result);
        }
        state.items.push(ModelItem::ToolResult(result.clone()));
        events.emit(RunEvent::ToolFinished { result });
    }
}
