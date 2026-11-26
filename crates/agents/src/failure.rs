//! Why an agent call failed. Shared by every runner, so a caller handles one closed set.

use crate::RunnerKind;

/// A failed agent call: the runner and model that failed, and why.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{} ({model}): {failure}", runner.as_str())]
pub struct AgentFailure {
    pub runner: RunnerKind,
    pub model: String,
    pub failure: Failure,
}

/// Why an agent call failed, judged from the runner's status codes and fixed error kinds. The
/// provider's own text is discarded: it can quote the request.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum Failure {
    /// No runner binary in the login `PATH` or the standard install folders, or none at the
    /// configured path.
    #[error("the agent CLI is not installed. Install it, then run the check again")]
    NotInstalled,
    /// The login shell environment could not be captured, so the runner cannot start.
    #[error("could not load the login shell environment ({0}). Check the shell startup files")]
    Environment(EnvironmentFailure),
    /// The provider refused the sign-in (401, 403, or a sign-in error kind).
    #[error("the agent CLI is not signed in. Run it in a terminal and sign in")]
    SignIn,
    /// The provider is limiting requests or the plan's usage limit is reached (429).
    #[error("the usage limit is reached. Wait for it to reset, then try again")]
    RateLimit,
    /// The provider or the network failed (408 or 5xx).
    #[error("the model service is unavailable. Try again later")]
    Unavailable,
    /// The runner could not start, or stopped before it replied.
    #[error("the agent CLI stopped before it replied. Check that it runs in a terminal")]
    Exited,
    /// The caller's deadline passed before the reply arrived.
    #[error("the agent gave no reply before the deadline")]
    Timeout,
    /// One turn gave no reply within the runner's turn limit, before the caller's deadline: the
    /// agent hung.
    #[error("the agent gave no reply within the turn limit")]
    TurnTimeout,
    /// The model stopped at its output limit.
    #[error("the reply stopped at the output limit before it was complete")]
    Truncated,
    /// The reply still did not match the schema after the repair turn.
    #[error("the reply did not match the schema, even after a repair turn")]
    InvalidReply,
    /// The provider refused the call for a reason outside the kinds above.
    #[error("the provider refused the call")]
    Rejected,
}

impl Failure {
    /// The value of the `error.kind` log field.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::NotInstalled => "not_installed",
            Self::Environment(_) => "environment",
            Self::SignIn => "sign_in",
            Self::RateLimit => "rate_limit",
            Self::Unavailable => "unavailable",
            Self::Exited => "exited",
            Self::Timeout => "timeout",
            Self::TurnTimeout => "turn_timeout",
            Self::Truncated => "truncated",
            Self::InvalidReply => "invalid_reply",
            Self::Rejected => "rejected",
        }
    }
}

/// Why the login shell environment could not be captured.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum EnvironmentFailure {
    /// `$SHELL` is not an absolute path.
    #[error("$SHELL is not an absolute path")]
    ShellNotAbsolute,
    /// The shell could not start, or exited with an error.
    #[error("the shell failed")]
    ShellFailed,
    /// The shell's startup files ran past the capture timeout.
    #[error("the shell took too long")]
    Timeout,
    /// The output had no single marker, a bad key, a duplicate key, or too many keys or bytes.
    #[error("the shell printed an unreadable environment")]
    Malformed,
    /// The environment has no `PATH`.
    #[error("the environment has no PATH")]
    NoPath,
    /// The environment has no `USER`, and `id -un` could not name the current user.
    #[error("the current user name could not be read")]
    NoUser,
}
