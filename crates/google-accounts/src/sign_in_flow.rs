//! The lifecycle of one sign-in the app starts: waiting for Google's redirect, then signed in,
//! refused or expired. One enum and a pure [`step`].

use lifefs_source_google_calendar::SignInError;

/// Why a sign-in ended without an account. No variant carries Google's text, a code or a token.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RefusalReason {
    /// The owner pressed Cancel on Google's consent page.
    Denied,
    /// Google's redirect carried another error, or no code.
    GoogleError,
    /// Google refused to trade the code for tokens.
    TokenExchangeFailed,
    /// Google sent no refresh token.
    NoRefreshToken,
    /// The account's email could not be read.
    EmailUnreadable,
    /// The account could not be stored.
    NotStored,
    /// The OAuth client changed while the owner was on Google's page. Sign in again.
    ClientChanged,
}

/// One sign-in's state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SignInState {
    /// The consent URL is out; the loopback listener waits for Google's redirect.
    Waiting,
    /// The account is stored with the scopes Google granted.
    SignedIn {
        email: String,
        granted_scopes: Vec<String>,
    },
    Refused {
        reason: RefusalReason,
    },
    /// No redirect came within 5 minutes.
    Expired,
}

impl SignInState {
    /// The state's name for a log line.
    #[must_use]
    pub const fn name(&self) -> &'static str {
        match self {
            Self::Waiting => "waiting",
            Self::SignedIn { .. } => "signed_in",
            Self::Refused { .. } => "refused",
            Self::Expired => "expired",
        }
    }
}

/// What ended the wait.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum SignInEvent {
    Stored {
        email: String,
        granted_scopes: Vec<String>,
    },
    Refused {
        reason: RefusalReason,
    },
    TimedOut,
}

/// A finished sign-in takes no more events.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("sign-in is {state} and takes no more events")]
pub(crate) struct SignInFinished {
    pub state: &'static str,
}

/// The state after `event`. Pure.
///
/// # Errors
/// [`SignInFinished`] when the sign-in already ended.
pub(crate) fn step(state: &SignInState, event: SignInEvent) -> Result<SignInState, SignInFinished> {
    match state {
        SignInState::Waiting => Ok(match event {
            SignInEvent::Stored {
                email,
                granted_scopes,
            } => SignInState::SignedIn {
                email,
                granted_scopes,
            },
            SignInEvent::Refused { reason } => SignInState::Refused { reason },
            SignInEvent::TimedOut => SignInState::Expired,
        }),
        SignInState::SignedIn { .. } | SignInState::Refused { .. } | SignInState::Expired => {
            Err(SignInFinished {
                state: state.name(),
            })
        }
    }
}

/// The event a failed [`lifefs_source_google_calendar::PendingSignIn::finish`] gives.
#[must_use]
pub(crate) fn failure_event(error: &SignInError) -> SignInEvent {
    let reason = match error {
        SignInError::TimedOut => return SignInEvent::TimedOut,
        SignInError::Refused { reason } if reason == "access_denied" => RefusalReason::Denied,
        SignInError::Refused { .. } | SignInError::Listen(_) | SignInError::OpenBrowser(_) => {
            RefusalReason::GoogleError
        }
        SignInError::TokenRequest(_) | SignInError::RefreshRefused(_) => {
            RefusalReason::TokenExchangeFailed
        }
        SignInError::NoRefreshToken => RefusalReason::NoRefreshToken,
        SignInError::UserInfo(_) => RefusalReason::EmailUnreadable,
    };
    SignInEvent::Refused { reason }
}
