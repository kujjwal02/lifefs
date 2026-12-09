//! Why a step did not succeed, in the job's terms.

use lifefs_core::{FailureCause, FailureKind, NetworkFault, Recurrence, RunProgress, StepFailure};

/// A failed step. The failure kind picks the retry schedule (decisions 18, 39). `error_text` is
/// kept on the job row and compared with the next failure; it is never logged.
#[derive(Debug, Clone, thiserror::Error)]
#[error("{error_text}")]
pub struct StepFault {
    pub failure: StepFailure,
    /// The job's own record of why it failed, set from the typed error, never from the text.
    pub cause: FailureCause,
    pub error_text: String,
}

impl StepFault {
    /// A store call failed. The database may be back on the next try. A stored value this build
    /// cannot read waits for a code change instead: a retry reads the same value.
    pub(crate) fn store(error: &lifefs_store::Error) -> Self {
        if matches!(
            error,
            lifefs_store::Error::StoredVariant(_)
                | lifefs_store::Error::StoredPipelineVersion(_)
                | lifefs_store::Error::Corrupt { .. }
                | lifefs_store::Error::UnknownLineType(_)
        ) {
            return Self::needs_code_fix(format!("store: {error}"));
        }
        Self {
            failure: StepFailure::Network {
                fault: NetworkFault::Service,
                progress: RunProgress::NoWork,
                // The store fills in the real recurrence from the row's last error.
                recurrence: Recurrence::New,
            },
            cause: FailureCause::Fault,
            error_text: format!("store: {error}"),
        }
    }

    /// A failure only a code change fixes, such as an observation the parser rejects. A deploy
    /// with a new pipeline version runs the job again.
    pub(crate) fn needs_code_fix(error_text: String) -> Self {
        Self {
            failure: StepFailure::NeedsCodeFix,
            cause: FailureCause::Fault,
            error_text,
        }
    }

    /// A failure the user fixes, such as settings that name no runner lifefs has.
    pub(crate) fn needs_user(error_text: String) -> Self {
        Self {
            failure: StepFailure::NeedsUser,
            cause: FailureCause::Fault,
            error_text,
        }
    }

    pub(crate) fn of_kind(kind: FailureKind, error_text: String) -> Self {
        let failure = match kind {
            FailureKind::Transient => StepFailure::Transient,
            FailureKind::NeedsUser => StepFailure::NeedsUser,
            FailureKind::NeedsCodeFix => StepFailure::NeedsCodeFix,
        };
        Self {
            failure,
            cause: FailureCause::Fault,
            error_text,
        }
    }

    /// The owner's edits refused the note write (decision 141). The job waits for the owner, and
    /// its stored cause lets a reader tell this from a fault without reading the text.
    pub(crate) fn edits_refused(error_text: String) -> Self {
        Self {
            failure: StepFailure::NeedsUser,
            cause: FailureCause::EditsRefused,
            error_text,
        }
    }
}
