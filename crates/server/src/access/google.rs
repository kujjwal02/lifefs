//! The Google account rows of the route table: the OAuth client, the sign-in the app starts,
//! and the accounts with their uses and the recordings keeper. Settings calls them with the
//! device token. Each write stores or drops a Google grant, so no agent opens any of them.

use lifefs_core::TokenScope;

use super::DEVICE_OR_MAIN_WINDOW;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum GoogleRoute {
    GetOAuthClient,
    PutOAuthClient,
    StartSignIn,
    SignInState,
    ListAccounts,
    SetAccountUse,
    SetMatchOrder,
    RemoveAccount,
    SetRecordingsKeeper,
}

impl GoogleRoute {
    pub(super) const fn method(self) -> &'static str {
        match self {
            Self::GetOAuthClient | Self::SignInState | Self::ListAccounts => "GET",
            Self::StartSignIn => "POST",
            Self::PutOAuthClient
            | Self::SetAccountUse
            | Self::SetMatchOrder
            | Self::SetRecordingsKeeper => "PUT",
            Self::RemoveAccount => "DELETE",
        }
    }

    pub(super) const fn template(self) -> &'static str {
        match self {
            Self::GetOAuthClient | Self::PutOAuthClient => "/google/oauth-client",
            Self::StartSignIn => "/google/sign-ins",
            Self::SignInState => "/google/sign-ins/{sign_in_id}",
            Self::ListAccounts => "/google/accounts",
            Self::SetAccountUse => "/google/accounts/{email}/uses/{google_use}",
            Self::SetMatchOrder => "/google/accounts/match-order",
            Self::RemoveAccount => "/google/accounts/{email}",
            Self::SetRecordingsKeeper => "/google/recordings-keeper",
        }
    }

    pub(super) const fn accepts(self) -> &'static [TokenScope] {
        match self {
            // Settings shows them; the main window's player names the account that holds a
            // recording.
            Self::GetOAuthClient | Self::SignInState | Self::ListAccounts => DEVICE_OR_MAIN_WINDOW,
            // A client secret, a grant on the owner's Google account, or where call media goes:
            // the owner's device only.
            Self::PutOAuthClient
            | Self::StartSignIn
            | Self::SetAccountUse
            | Self::SetMatchOrder
            | Self::RemoveAccount
            | Self::SetRecordingsKeeper => &[TokenScope::Device],
        }
    }
}
