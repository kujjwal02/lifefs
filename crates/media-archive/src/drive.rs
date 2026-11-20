//! The Google Drive v3 client: token, request rules, folders and file metadata. From mc
//! `crates/pipeline/src/drive.rs`, on the async HTTP client. Nothing here logs: a request URL can
//! hold an upload session, which is a credential.

use std::time::Duration;

use lifefs_source_google_calendar::OAuthClient;
use lifefs_source_sdk::SourceError;
use oauth2::RefreshToken;
use reqwest::{RequestBuilder, Response, StatusCode};
use serde::Deserialize;
use tokio::sync::Mutex;

use crate::error::DriveError;

/// The app sees only the files it created. The Drive sign-in must ask for this scope.
pub const DRIVE_FILE_SCOPE: &str = "https://www.googleapis.com/auth/drive.file";

pub(crate) const FILES_URL: &str = "https://www.googleapis.com/drive/v3/files";
pub(crate) const UPLOAD_URL: &str = "https://www.googleapis.com/upload/drive/v3/files";
const FOLDER_MEDIA_TYPE: &str = "application/vnd.google-apps.folder";
pub(crate) const FILE_FIELDS: &str = "id,size,sha256Checksum,trashed";
const CONNECT_TIMEOUT: Duration = Duration::from_secs(30);
pub(crate) const METADATA_TIMEOUT: Duration = Duration::from_secs(30);
const ROOT_FOLDER_ID: &str = "root";

/// One signed-in account's Drive. `Debug` hides every token.
pub struct DriveClient {
    pub(crate) http: reqwest::Client,
    credential: DriveCredential,
    /// Empty until the first request; replaced after a 401.
    access_token: Mutex<String>,
    root_folder: String,
}

/// How the client gets a new access token when Drive refuses the one it holds.
enum DriveCredential {
    /// The server: it holds the refresh token and the OAuth client secret.
    RefreshToken {
        /// Boxed: the client is 700+ bytes and the access-token variant holds nothing.
        oauth: Box<OAuthClient>,
        refresh_token: RefreshToken,
    },
    /// The desktop: it holds one short-lived access token and no way to renew it.
    AccessTokenOnly,
}

/// What Drive reports for one file.
#[derive(Debug, Clone)]
pub(crate) struct RemoteFile {
    pub id: String,
    pub size_bytes: Option<u64>,
    pub sha256: Option<String>,
    pub is_trashed: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WireFile {
    id: String,
    /// Drive sends the size as a decimal string.
    size: Option<String>,
    sha256_checksum: Option<String>,
    #[serde(default)]
    trashed: bool,
}

impl From<WireFile> for RemoteFile {
    fn from(wire: WireFile) -> Self {
        Self {
            id: wire.id,
            size_bytes: wire.size.and_then(|size| size.parse().ok()),
            sha256: wire.sha256_checksum,
            is_trashed: wire.trashed,
        }
    }
}

#[derive(Deserialize)]
struct FileList {
    files: Vec<WireFile>,
}

#[derive(Deserialize)]
struct ErrorBody {
    error: ErrorDetail,
}

#[derive(Deserialize)]
struct ErrorDetail {
    #[serde(default)]
    errors: Vec<ErrorReason>,
}

#[derive(Deserialize)]
struct ErrorReason {
    #[serde(default)]
    reason: String,
}

impl DriveClient {
    /// For a process that holds the refresh token: the server only. `refresh_token` is the
    /// `drive_refresh_token` secret; `root_folder` is the setting `drive.root_folder`. No
    /// request is sent here.
    ///
    /// # Errors
    /// [`DriveError::Other`] when the HTTP client cannot be built or `root_folder` is blank.
    pub fn new(
        oauth: OAuthClient,
        refresh_token: String,
        root_folder: String,
    ) -> Result<Self, DriveError> {
        let credential = DriveCredential::RefreshToken {
            oauth: Box::new(oauth),
            refresh_token: RefreshToken::new(refresh_token),
        };
        Self::with_credential(credential, String::new(), root_folder)
    }

    /// For the desktop: `access_token` is the short-lived token the server's
    /// `POST /google/drive/token` returned. When Drive refuses it, the call fails with
    /// [`DriveError::AccessTokenExpired`] and the caller asks the server for a new one.
    ///
    /// # Errors
    /// [`DriveError::Other`] when the HTTP client cannot be built or `root_folder` is blank,
    /// [`DriveError::AccessTokenExpired`] when `access_token` is blank.
    pub fn with_access_token(
        access_token: String,
        root_folder: String,
    ) -> Result<Self, DriveError> {
        if access_token.trim().is_empty() {
            return Err(DriveError::AccessTokenExpired);
        }
        Self::with_credential(DriveCredential::AccessTokenOnly, access_token, root_folder)
    }

    fn with_credential(
        credential: DriveCredential,
        access_token: String,
        root_folder: String,
    ) -> Result<Self, DriveError> {
        if root_folder.trim().is_empty() {
            return Err(DriveError::Other {
                message: "drive.root_folder must not be blank".to_owned(),
            });
        }
        let http = reqwest::Client::builder()
            // Drive answers each call directly. A redirect would carry the bearer token.
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(CONNECT_TIMEOUT)
            .build()
            .map_err(|error| DriveError::Other {
                message: format!("HTTP client setup: {error}"),
            })?;
        Ok(Self {
            http,
            credential,
            access_token: Mutex::new(access_token),
            root_folder,
        })
    }

    /// Finds or creates `<root_folder>/<call_folder_name>` in My Drive.
    pub(crate) async fn ensure_call_folder(
        &self,
        call_folder_name: &str,
    ) -> Result<String, DriveError> {
        let root = self
            .ensure_folder(&self.root_folder, ROOT_FOLDER_ID)
            .await?;
        self.ensure_folder(call_folder_name, &root).await
    }

    /// Finds or creates the folder `name` inside `parent`.
    pub(crate) async fn ensure_folder(
        &self,
        name: &str,
        parent: &str,
    ) -> Result<String, DriveError> {
        let query = format!(
            "name = '{}' and '{}' in parents and mimeType = '{FOLDER_MEDIA_TYPE}' and trashed = false",
            escape_query(name),
            escape_query(parent),
        );
        if let Some(folder) = self.first_match(&query).await? {
            return Ok(folder.id);
        }
        let metadata = serde_json::json!({
            "name": name,
            "mimeType": FOLDER_MEDIA_TYPE,
            "parents": [parent],
        });
        let response = self
            .call("the parent folder", |http| {
                http.post(FILES_URL)
                    .query(&[("fields", FILE_FIELDS)])
                    .timeout(METADATA_TIMEOUT)
                    .json(&metadata)
            })
            .await?;
        Ok(read_file(response).await?.id)
    }

    /// The oldest file named `name` in `parent` that is not in the trash.
    pub(crate) async fn find_file(
        &self,
        name: &str,
        parent: &str,
    ) -> Result<Option<RemoteFile>, DriveError> {
        let query = format!(
            "name = '{}' and '{}' in parents and mimeType != '{FOLDER_MEDIA_TYPE}' and trashed = false",
            escape_query(name),
            escape_query(parent),
        );
        self.first_match(&query).await
    }

    async fn first_match(&self, query: &str) -> Result<Option<RemoteFile>, DriveError> {
        let fields = format!("files({FILE_FIELDS})");
        let response = self
            .call("the parent folder", |http| {
                http.get(FILES_URL).timeout(METADATA_TIMEOUT).query(&[
                    ("q", query),
                    ("spaces", "drive"),
                    ("fields", fields.as_str()),
                    // Two entries of one name can exist after a lost create reply; every run
                    // settles on the oldest.
                    ("orderBy", "createdTime"),
                    ("pageSize", "1"),
                ])
            })
            .await?;
        let list: FileList = response.json().await.map_err(network_error)?;
        Ok(list.files.into_iter().next().map(RemoteFile::from))
    }

    /// The metadata Drive holds now for file `id`.
    pub(crate) async fn file(&self, id: &str) -> Result<RemoteFile, DriveError> {
        let url = file_url(id);
        let response = self
            .call("the file", |http| {
                http.get(&url)
                    .query(&[("fields", FILE_FIELDS)])
                    .timeout(METADATA_TIMEOUT)
            })
            .await?;
        read_file(response).await
    }

    /// Sends a Drive API request with the bearer token, and once more with a new token after a
    /// 401. `what` names the thing a 404 says is missing.
    pub(crate) async fn call(
        &self,
        what: &str,
        request: impl Fn(&reqwest::Client) -> RequestBuilder,
    ) -> Result<Response, DriveError> {
        let token = self.bearer().await?;
        let response = request(&self.http)
            .bearer_auth(&token)
            .send()
            .await
            .map_err(network_error)?;
        if response.status() != StatusCode::UNAUTHORIZED {
            return accepted(response, what).await;
        }
        let token = self.refresh().await?;
        let response = request(&self.http)
            .bearer_auth(&token)
            .send()
            .await
            .map_err(network_error)?;
        accepted(response, what).await
    }

    async fn bearer(&self) -> Result<String, DriveError> {
        let held = self.access_token.lock().await.clone();
        if held.is_empty() {
            return self.refresh().await;
        }
        Ok(held)
    }

    async fn refresh(&self) -> Result<String, DriveError> {
        let (oauth, refresh_token) = match &self.credential {
            DriveCredential::RefreshToken {
                oauth,
                refresh_token,
            } => (oauth, refresh_token),
            DriveCredential::AccessTokenOnly => return Err(DriveError::AccessTokenExpired),
        };
        let token = oauth
            .access_token(refresh_token)
            .await
            .map_err(|error| match error {
                SourceError::NeedsAuth { .. } | SourceError::CursorExpired => {
                    DriveError::SignInAgain
                }
                // The token endpoint's faults clear by themselves.
                SourceError::Fault { detail, .. } => DriveError::Network { message: detail },
            })?;
        let secret = token.secret().clone();
        (*self.access_token.lock().await).clone_from(&secret);
        Ok(secret)
    }
}

impl std::fmt::Debug for DriveClient {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("DriveClient")
            .field("root_folder", &self.root_folder)
            .finish_non_exhaustive()
    }
}

pub(crate) async fn read_file(response: Response) -> Result<RemoteFile, DriveError> {
    let wire: WireFile = response.json().await.map_err(network_error)?;
    Ok(wire.into())
}

/// Passes a success through and turns a refusal into a [`DriveError`]. The message holds the
/// status and Google's reason code, never the reply body.
pub(crate) async fn accepted(response: Response, what: &str) -> Result<Response, DriveError> {
    let status = response.status();
    // 308 is how an upload session says "send more".
    if status.is_success() || status == StatusCode::PERMANENT_REDIRECT {
        return Ok(response);
    }
    let reason = response
        .json::<ErrorBody>()
        .await
        .ok()
        .and_then(|body| body.error.errors.into_iter().next())
        .map(|first| first.reason)
        .unwrap_or_default();
    Err(match (status, reason.as_str()) {
        (StatusCode::NOT_FOUND, _) => DriveError::NotFound {
            what: what.to_owned(),
        },
        (StatusCode::UNAUTHORIZED, _)
        | (StatusCode::FORBIDDEN, "insufficientPermissions" | "insufficientFilePermissions") => {
            DriveError::SignInAgain
        }
        (StatusCode::FORBIDDEN, "storageQuotaExceeded" | "quotaExceeded") => {
            DriveError::QuotaExceeded
        }
        (StatusCode::TOO_MANY_REQUESTS, _)
        | (StatusCode::FORBIDDEN, "rateLimitExceeded" | "userRateLimitExceeded") => {
            DriveError::Network {
                message: format!("rate limited ({status})"),
            }
        }
        (status, _) if status.is_server_error() => DriveError::Network {
            message: format!("Drive answered {status}"),
        },
        (status, reason) => DriveError::Other {
            message: format!("{status} {reason}"),
        },
    })
}

pub(crate) fn file_url(id: &str) -> String {
    // A Drive id holds only letters, digits, `-` and `_`; anything else must not reach the path.
    let safe_id: String = id
        .chars()
        .filter(|character| character.is_ascii_alphanumeric() || matches!(character, '-' | '_'))
        .collect();
    format!("{FILES_URL}/{safe_id}")
}

fn escape_query(value: &str) -> String {
    value.replace('\\', "\\\\").replace('\'', "\\'")
}

pub(crate) fn network_error(error: reqwest::Error) -> DriveError {
    // `without_url`: an upload session URL is a credential.
    DriveError::Network {
        message: error.without_url().to_string(),
    }
}
