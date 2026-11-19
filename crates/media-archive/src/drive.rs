//! The Google Drive v3 client. From mc `crates/pipeline/src/drive.rs`, async.

use lifefs_source_google_calendar::OAuthClient;
use oauth2::RefreshToken;
use tokio::sync::Mutex;

use crate::error::DriveError;

/// The app sees only the files it created. The sign-in must ask for this scope.
pub const DRIVE_FILE_SCOPE: &str = "https://www.googleapis.com/auth/drive.file";

/// One signed-in account's Drive. `Debug` hides both tokens.
pub struct DriveClient {
    pub(crate) http: reqwest::Client,
    pub(crate) oauth: OAuthClient,
    pub(crate) refresh_token: RefreshToken,
    /// Empty until the first request; replaced after a 401.
    pub(crate) access_token: Mutex<String>,
}

impl DriveClient {
    /// `refresh_token` is the one the Google sign-in stored as a secret. No request is sent here.
    ///
    /// # Errors
    /// [`DriveError::Other`] when the HTTP client cannot be built.
    pub fn new(oauth: OAuthClient, refresh_token: String) -> Result<Self, DriveError> {
        let _ = (oauth, refresh_token);
        todo!("client body lands in the next commit")
    }
}

impl std::fmt::Debug for DriveClient {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.debug_struct("DriveClient").finish_non_exhaustive()
    }
}
