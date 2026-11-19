//! Opens `lifefs://call/...` and `meetingcapture://call/...` links from a note. macOS hands the
//! URL to the running app; the app shows the call folder or the stem file in Finder. The schemes
//! are registered in `Info.plist`, which only a bundled app has.

use lifefs_core::{MediaLink, MediaTarget};
use tauri::{AppHandle, Manager as _};
use tauri_plugin_opener::OpenerExt as _;

use crate::DesktopState;

/// Handles the URLs of one `RunEvent::Opened`. A URL that is not a media link is ignored: no
/// other link kind is registered.
pub fn open_all(app: &AppHandle, urls: &[url::Url]) {
    for url in urls {
        open(app, url.as_str());
    }
}

fn open(app: &AppHandle, url: &str) {
    let link = match MediaLink::parse(url) {
        Ok(link) => link,
        Err(error) => {
            // The error names the link's form, never its folder.
            tracing::warn!(error.kind = "media_link.invalid", exception.message = %error, "a media link did not parse");
            return;
        }
    };
    let calls_dir = app.state::<DesktopState>().dirs().call_media();
    let path = link.path_in(&calls_dir);
    if !path.exists() {
        crate::log::warn(
            "media_link.target_missing",
            "a media link's file or folder is not on this Mac",
        );
        return;
    }
    let opened = match link.target {
        // A folder opens as a Finder window; a file is selected in its folder.
        MediaTarget::Folder => app
            .opener()
            .open_path(path.to_string_lossy(), None::<&str>),
        MediaTarget::Video | MediaTarget::Stem { .. } => app.opener().reveal_item_in_dir(&path),
    };
    if opened.is_err() {
        crate::log::warn("media_link.open_failed", "Finder did not open a media link");
    }
}
