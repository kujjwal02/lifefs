//! The Google OAuth client every Google feature shares: Calendar pulls, the Drive archive, Drive
//! playback and the Google accounts (decision 13). Not a source: the calendar source and
//! `lifefs-google-accounts` both depend on it, so a Drive change leaves the calendar source alone.
//!
//! - [`OAuthClient`]: the "Desktop app" OAuth client and the HTTP client every Google call uses.
//!   [`OAuthClient::narrowed_access_token`] mints a token for one scope.
//! - [`RevokeEndpoint`]: ends a grant with the refresh token alone, no client needed.
//! - [`start_sign_in`] and [`sign_in`]: authorization code with PKCE and a loopback redirect. The
//!   caller stores the refresh token in the secrets table. [`account_of`] reads which account an
//!   imported refresh token belongs to.
//! - [`scopes`]: each scope lifefs asks for, named once.

mod oauth;
mod revoke;
pub mod scopes;
mod sign_in;

pub use oauth::{NarrowedAccessToken, OAuthClient, OAuthClientError};
pub use revoke::{Revocation, RevokeEndpoint, RevokeError};
pub use sign_in::{
    GoogleGrant, GrantOwner, PendingSignIn, SIGN_IN_TIMEOUT, SignInError, SignInRequest, SignedIn,
    account_of, sign_in, start_sign_in,
};
