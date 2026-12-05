//! Presentation-only mapping; raw diagnostics and operation identifiers remain intact.
pub(super) fn presentation(reason: &str) -> crate::i18n::UiMessage {
    let (code, details) = reason.split_once(':').unwrap_or((reason, ""));
    if code == "worktree_restore_changed" {
        let (old, current) = details.split_once(':').unwrap_or_default();
        return crate::i18n::UiMessage::new("worktree.restore_changed")
            .arg("old", old)
            .arg("current", current);
    }
    if matches!(
        code,
        "worktree_branch_in_use" | "worktree_operation_pending"
    ) {
        let key = if code == "worktree_branch_in_use" {
            "worktree.branch_in_use"
        } else {
            "worktree.operation_pending"
        };
        return crate::i18n::UiMessage::new(key).arg("path", details);
    }
    let key = match code {
        "file_conflict" | "draft_conflict" | "git_changed" => "dev.conflict",
        "cleanup_failed" => "dev.cleanup_failed",
        "cancelled" => "dev.cancelled",
        "path_denied" => "dev.path_denied",
        "model_unavailable" => "dev.model_unavailable",
        "generation_rate_limited" => "dev.generation_rate_limited",
        "generation_empty" | "generation_failed" | "generation_not_reduced" => {
            "dev.generation_failed"
        }
        "terminal_observer" => "dev.observer",
        "operation_unknown" => "dev.operation_unknown",
        "file_large" => "dev.file_large",
        "directory_large" => "dev.directory_large",
        "terminal_limit" => "dev.terminal_limit",
        "submission_conflicts" => "dev.submission_conflicts",
        "invalid_commit_instructions" => "dev.invalid_commit_instructions",
        "nothing_staged" => "dev.nothing_staged",
        "git_repository_missing" => "dev.git_repository_missing",
        "git_output_large" => "dev.git_output_large",
        "git_scope" => "dev.git_scope",
        "git_busy" | "state_busy" | "terminal_busy" => "dev.busy",
        "state_corrupt" => "dev.state_corrupt",
        "worktree_not_found" => "worktree.not_found",
        "worktree_dirty" => "worktree.remove_dirty",
        "worktree_remove_denied" => "worktree.remove_denied",
        "worktree_remove_index" => "worktree.remove_index",
        "worktree_path_occupied" => "worktree.path_occupied",
        "worktree_path_reserved" => "worktree.path_reserved",
        "worktree_name" => "worktree.invalid_name",
        "worktree_branch" => "worktree.invalid_branch",
        "worktree_branch_exists" => "worktree.branch_exists",
        "worktree_branch_missing" => "worktree.branch_missing",
        "worktree_restore_new_branch" => "worktree.restore_new_branch",
        "worktree_restore_options" => "worktree.restore_options",
        "worktree_unreachable" => "worktree.unreachable",
        "worktree_unmerged" => "worktree.carry_unmerged",
        "worktree_carry_limit" => "worktree.carry_limit",
        "worktree_carry_unsupported" => "worktree.carry_unsupported",
        "spawn-not-found" => "worktree.git_unavailable",
        _ => "dev.failed",
    };
    crate::i18n::UiMessage::new(key)
}
