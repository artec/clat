//! Narrow internal client ports. Stateful owners are deliberately not exported.
//! This surface is not a plugin ABI; internal workspace crates evolve together.
pub mod acp {
    pub use crate::acp::Interaction;
}
pub mod presentation {
    pub use crate::i18n::*;
}
pub mod jobs {
    pub use crate::application::{JobOutput, JobView, JobsReader};
    pub use crate::background_jobs::command::{JobUserCommand, parse_job_command};
}
pub mod schedules {
    pub use crate::application::{
        Consumption, Delivery, DeliveryPhase, Rule, RulePhase, RuleReview, ScheduleDraft, TimeRule,
        Trigger, WorkBudget,
    };
    pub use crate::scheduler::command::{ScheduleCommand, parse_schedule_command};
}
pub mod web {
    pub use crate::application::{FetchProvider, WebSettingsEdit, WebSettingsView};
}
pub mod git_read {
    pub use crate::development::{GitReadClient, GitReadQuery};
}
pub mod subagents {
    pub use crate::subagent::{
        SubagentListDto, SubagentRole, SubagentRunItemDto, SubagentRunStatus,
    };
}
pub use crate::session::id::SessionId;
pub use crate::session::use_cases::SessionSummary;
// AG-DOGFOOD-4 返工 F1（E4）：前端展示面共享 core 的单一脱敏原语
//（INV-K1 的 redact_secrets）。provider/journal 出口已按不变量脱敏；
// 前端转录入口对绕过那些出口的错误来源（异常宿主帧、宿主 worker
// 崩溃文案等）补同一道闸，跨端一致、不另立词表。
pub use crate::redact::redact_secrets;
pub mod host {
    pub use crate::application::account_allowances::AccountAllowance;
    pub use crate::application::{WorkspaceDirectoryEntry, WorkspaceUpdate};
    pub use crate::host_client::PackagedBackend;
    pub use crate::host_client::browser::{open_link, open_web_url};
    pub use crate::host_client::{
        FocusReporter, HostNotification, NotificationCompletion, NotificationOutcome,
    };
    pub use crate::host_client::{HostSessionSharePreview, HostSharedInput, PreparedSharedMessage};
    pub use crate::native_tools::ui_activity::{
        ComputerUseActivity, ComputerUseKind, ComputerUsePreview, ComputerUseSnapshot,
        ComputerUseTarget,
    };
    pub use crate::providers::format_quota_percent;
    pub fn journal_format_version() -> u32 {
        crate::session::compat::SESSION_FORMAT_VERSION
    }
    pub fn wire_version() -> u64 {
        crate::wire::WIRE_VERSION
    }
    pub use crate::host_client::{BackendConnection, HostManagementArgs, PluginReviewTicket};
    pub use crate::host_client::{
        HOST_PROTOCOL_VERSION, HostCallError, HostClient, HostEvent, HostEvents,
        HostEventsInterrupt, HostModelChoices, decode_host_approval, decode_host_event,
    };
}
pub mod permission {
    pub use crate::permission::{PermissionDecision, PermissionMode, PermissionRequest};
}
pub mod command {
    pub use crate::command::CommandGroup;
}
pub mod input {
    pub use crate::application::{
        InputDraft, PendingInputEdit, PendingInputView, PendingInputsView,
    };
    pub use crate::input::InputPlacement;
}
pub mod model_setup {
    pub use crate::application::{ModelSetupOperation, ModelSetupView};
}
pub mod interaction {
    pub use crate::interaction::{
        AskAnswer, AskOption, AskQuestion, AskQuestionPresentation, UserAsker,
    };
}
pub mod draft {
    pub use crate::draft::DraftImageStore;

    pub fn image_snapshot(path: &std::path::Path) -> Result<(&'static str, Vec<u8>), String> {
        let bytes = file_snapshot(path, crate::media::MAX_ATTACHMENT_BYTES)?;
        crate::media::validate_source_header(path, &bytes)?;
        let mime = crate::media::media_type_for_path(path).ok_or("unknown image type")?;
        Ok((mime, bytes))
    }

    pub fn file_snapshot(path: &std::path::Path, limit: u64) -> Result<Vec<u8>, String> {
        use crate::session::attachments::{
            open_private_regular_file_no_follow, read_open_file_verified_snapshot,
        };

        let (mut file, metadata) =
            open_private_regular_file_no_follow(path).map_err(|error| error.to_string())?;
        if metadata.len() > limit {
            return Err("attachment exceeds the configured byte limit".into());
        }
        read_open_file_verified_snapshot(&mut file, path, metadata.len())
            .map_err(|error| error.to_string())
    }
}
pub mod private_fs {
    pub use crate::private_fs::write_text_atomic;
}
pub mod session {
    pub fn decode_assistant_stream(
        value: &serde_json::Value,
    ) -> Result<Vec<serde_json::Value>, String> {
        crate::session::assistant_stream::expand_assistant_stream(value)
            .map(|chunks| chunks.into_iter().map(|chunk| chunk.chunk).collect())
    }
    pub mod catalog {
        pub use crate::session::catalog::is_known_type;
    }
    pub mod event {
        pub use crate::session::event::{SessionEvent, SurfaceOp};
    }
    pub mod id {
        pub use crate::session::id::SessionId;
    }
    pub mod path_layout {
        pub use crate::session::path_layout::{encode_segment, project_key};
    }
    pub mod replay {
        pub use crate::session::replay::{
            CompactionDisclosure, ReplayAdapter, ReplayEvent, ReplayRetryFailure, ReplayTurnEnd,
        };
    }
    pub mod attachments {
        pub use crate::session::attachments::{MAX_IMAGES_PER_MESSAGE, MAX_RAW_BATCH_BYTES};
    }
}

pub mod upgrade {
    pub use crate::upgrade::discovery;
    pub use crate::upgrade::resume::{
        ResumeAction, accept_chunk, classify_resume, desktop_partial_dir, existing_prefix,
        incoming_path, keep_longer_prefix, partial_path, replace_file, resume_total,
        retain_partial,
    };
    pub use crate::upgrade::{UpgradeOutcome, UpgradeProgress, upgrade_with_progress};
}

/// Read-only history search and inspection.
pub mod history {
    pub use crate::application::{
        ConversationMessage, ConversationPage, ConversationRequest, HistoryEventRead,
        HistoryEventRow, HistoryEventsPage, HistoryEventsRequest, HistoryHit, HistoryPage,
        HistoryReadRequest, HistoryReader, HistoryReference, HistorySearch, OperationDetail,
        OperationDetailRequest, OperationFilter, OperationRow, OperationsPage, OperationsRequest,
        SessionShare, SessionShareReader, SessionShareSelection, TrajectoryDetail,
        TrajectoryDetailRequest, TrajectoryPage, TrajectoryRequest,
    };
    pub use crate::session_query::command::{HistoryCommandRequest, parse_history_command};

    pub fn unpack_dsh_archive(
        zip: &std::path::Path,
        home: &std::path::Path,
        project: Option<&std::path::Path>,
    ) -> Result<(), crate::application::ApplicationError> {
        crate::session::portable::unpack_dsh_archive(zip, home, project)
    }
}

pub mod workflow {
    pub use crate::application::{PlanDocument, WorkflowIntent, WorkflowRequest};
}

pub mod development {
    pub use crate::application::{DevelopmentService, GitModel, OperationView};
}

pub mod local_process {
    pub use crate::process::SupervisedChild;
}

pub mod legal {
    pub use crate::legal::{editor_text, product_text, text};
}
