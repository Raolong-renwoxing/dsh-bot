pub mod approval;
pub mod audit;
pub mod escape;
pub mod merge;
pub mod questions;
pub mod service;
pub mod stream;
pub mod workspace_guard;

pub use approval::{parse_approval_text, ApprovalBroker, ApprovalDecision, ApprovalRequest, PendingApprovalView};
pub use audit::{AuditEntry, AuditLog};
pub use escape::{parse_escape_command, EscapeCommand};
pub use merge::{ChatMessageMerger, MergedSubmission};
pub use questions::{parse_question_reply, QuestionBroker, QuestionOption, QuestionOutcome, QuestionPromptItem};
pub use service::{AppOverview, CatalogsView, GatewayEvent, GatewayService, McpStatusSnapshot, WeComChannelUpsertInput};
pub use stream::StreamDispatcher;
pub use workspace_guard::{
    evaluate_workspace_switch, is_permission_escalation, match_workspace_candidate,
    resolve_effective_cwd, same_directory, WorkspaceCandidate, WorkspaceSwitchCheck,
};
