//! Model instructions and the display projection of recorded goal rounds.
use super::GoalState;
use serde_json::Value;

const ROUND_OPEN: &str = "<goal_round>\n";
const OBJECTIVE_OPEN: &str = "\n<objective>";
const ROUND_TAIL: &str = "</objective>\nContinue the goal. Use update_goal with the exact revision to record progress, block with a concrete reason, or submit completion when the verifier is satisfied.\n</goal_round>";

pub(crate) const LEGACY_GOAL_TITLE: &str = "<goal_round>";

pub(crate) enum GoalRoundDisplay<'a> {
    Initial(&'a str),
    Continuation,
}

/// Display an already-recorded Goal round without changing its model content.
/// Only a durable Goal origin can hide a continuation or unwrap the prompt.
pub(crate) fn goal_round_display(data: &Value) -> Option<GoalRoundDisplay<'_>> {
    let source = &data["source"];
    if source["kind"].as_str()? != "goal" {
        return None;
    }
    if source["round"].as_u64()? > 1 {
        return Some(GoalRoundDisplay::Continuation);
    }
    let (_, body) = data["content"][0]["text"]
        .as_str()?
        .strip_prefix(ROUND_OPEN)?
        .split_once(OBJECTIVE_OPEN)?;
    Some(GoalRoundDisplay::Initial(body.strip_suffix(ROUND_TAIL)?))
}

pub(super) fn render_round_prompt(state: &GoalState, round: u32) -> String {
    format!(
        "{ROUND_OPEN}<goal_id>{}</goal_id>\n<revision>{}</revision>\n<round>{}</round>{OBJECTIVE_OPEN}{}{ROUND_TAIL}",
        state.id, state.revision, round, state.objective
    )
}

/// Keep the round's objective stable. Only the current request can direct a write.
pub(super) fn injection(view: &super::GoalView, execute: bool) -> super::GoalInjection {
    let state = &view.state;
    let running = execute && view.armed && state.phase == super::GoalPhase::Active;
    let scope = if running {
        "CLAT active goal context at round start. Follow the latest goal state below. Execution counters are accounting only. There is no local Goal token, round, time or failure-count cap. Historical limit fields are inactive. Completion requires the configured verifier or explicit human acceptance."
    } else {
        "Saved CLAT goal (background only). Do not resume or advance it based on this context. Follow the current user request."
    };
    let instructions = format!("{scope}\nid={}\nobjective: {}", state.id, state.objective);
    let mut dynamic_tail = format!(
        "Current CLAT goal state (supersedes earlier revisions):\nid={} revision={} phase={} armed={} rounds={} tokens={} elapsedMs={} failures={}",
        state.id,
        state.revision,
        state.phase.as_str(),
        view.armed,
        state.rounds_started,
        state.tokens_used,
        state.elapsed_ms,
        state.failures,
    );
    if let Some(progress) = &state.last_result {
        dynamic_tail.push_str("\nRecorded progress or feedback (reference only):\n");
        dynamic_tail.push_str(progress);
    }
    if let Some(reason) = &state.blocked_reason {
        dynamic_tail.push_str(&format!("\nBlocked ({}): {}", reason.code, reason.message));
    }
    dynamic_tail.push_str(if running {
        "\nUse update_goal with the revision above as expected_revision for progress, a blocker, or a completion candidate."
    } else if state.phase == super::GoalPhase::Active {
        "\nAutomatic continuation is off. Only update this goal if the user explicitly requests it and the tool is available."
    } else {
        "\nThis goal is not running. Do not advance it or repeat a completion request."
    });
    super::GoalInjection {
        instructions,
        dynamic_tail,
        header: serde_json::json!({
            "id": state.id, "revision": state.revision, "phase": state.phase.as_str(),
            "armed": view.armed, "roundsStarted": state.rounds_started, "limits": super::GoalLimits::default(),
        }),
    }
}
