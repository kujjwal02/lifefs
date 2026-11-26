//! Opens Google's pages of the in-app sign-in in the default browser: the consent page of a
//! sign-in the server started, and the Google Cloud page where the owner creates the OAuth
//! client. The sign-in needs the owner's own browser, where Google knows their accounts, so the
//! webview never loads these pages. The commands open only these two kinds of link.

use tauri::AppHandle;
use tauri_plugin_opener::OpenerExt as _;

use crate::commands::CommandError;
use crate::opener_failure::opener_failure;

/// The only host a Google consent link names.
const CONSENT_HOST: &str = "accounts.google.com";

/// Where the owner creates a Desktop app OAuth client.
const CLOUD_CREDENTIALS_URL: &str = "https://console.cloud.google.com/apis/credentials";

fn open_link(app: &AppHandle, link: &str, failure: &'static str) -> Result<(), CommandError> {
    app.opener().open_url(link, None::<&str>).map_err(|error| {
        tracing::warn!(
            error.kind = "google_link.open_failed",
            error.type = opener_failure(&error),
            "the browser did not open a Google page"
        );
        CommandError::new(failure)
    })
}

/// Opens `consent_url`, which `POST /google/sign-ins` returned, in the default browser.
///
/// # Errors
///
/// A message for the owner when the link is not Google's consent page or the browser does not
/// open.
#[tauri::command]
#[specta::specta]
#[allow(
    clippy::needless_pass_by_value,
    reason = "Tauri hands commands their arguments by value"
)]
pub fn open_google_consent(app: AppHandle, consent_url: String) -> Result<(), CommandError> {
    let link = url::Url::parse(&consent_url)
        .ok()
        .filter(|link| link.scheme() == "https" && link.host_str() == Some(CONSENT_HOST))
        .ok_or_else(|| {
            crate::warn_limit::warn(
                "google_link.refused",
                "the settings window asked to open a link that is no Google consent page",
            );
            CommandError::new("The server's sign-in link is not a Google page. Try again.")
        })?;
    open_link(
        &app,
        link.as_str(),
        "The browser did not open Google's sign-in page. Try again.",
    )
}

/// Opens the Google Cloud credentials page in the default browser.
///
/// # Errors
///
/// A message for the owner when the browser does not open.
#[tauri::command]
#[specta::specta]
#[allow(
    clippy::needless_pass_by_value,
    reason = "Tauri hands commands their arguments by value"
)]
pub fn open_google_cloud_credentials(app: AppHandle) -> Result<(), CommandError> {
    open_link(
        &app,
        CLOUD_CREDENTIALS_URL,
        "The browser did not open Google Cloud. Go to console.cloud.google.com.",
    )
}
