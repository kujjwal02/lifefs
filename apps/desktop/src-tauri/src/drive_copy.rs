//! Opens the Drive copy of an imported recording in the default browser. The meeting page offers
//! it when meeting-capture's purge deleted the files from this Mac (cutover stage 6). The main
//! window's navigation guard keeps every other origin out of the webview, so the browser opens
//! the link, and only a Drive file link is opened.

use tauri::AppHandle;
use tauri_plugin_opener::OpenerExt as _;

use crate::commands::CommandError;
use crate::opener_failure::opener_failure;

/// The only host a Drive file link names.
const DRIVE_HOST: &str = "drive.google.com";

/// Opens `drive_url`, which the server's imported recording listed, in the default browser.
///
/// # Errors
///
/// A message for the owner when the link is no Drive file link or the browser does not open.
#[tauri::command]
#[specta::specta]
// Tauri hands commands their arguments by value.
#[allow(clippy::needless_pass_by_value)]
pub fn open_drive_copy(app: AppHandle, drive_url: String) -> Result<(), CommandError> {
    let link = url::Url::parse(&drive_url)
        .ok()
        .filter(|link| link.scheme() == "https" && link.host_str() == Some(DRIVE_HOST))
        .ok_or_else(|| {
            crate::warn_limit::warn(
                "drive_copy.refused",
                "the meeting page asked to open a link that is no Drive file link",
            );
            CommandError::new("The recording's Drive link is not one this app opens.")
        })?;
    app.opener()
        .open_url(link.as_str(), None::<&str>)
        .map_err(|error| {
            tracing::warn!(
                error.kind = "drive_copy.open_failed",
                error.type = opener_failure(&error),
                "the browser did not open a Drive link"
            );
            CommandError::new("The browser did not open the Drive copy. Try again.")
        })
}
