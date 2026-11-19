//! Opens `lifefs://call/...` and `meetingcapture://call/...` links from a note. macOS hands the
//! URL to the running app; the app opens the main window on the call, in the player. The schemes
//! are registered in `Info.plist`, which only a bundled app has.

use lifefs_core::MediaLink;
use tauri::{AppHandle, Manager as _};

use crate::DesktopState;
use crate::main_view_ids::CallFolderName;
use crate::windows::MainTarget;

/// Handles the URLs of one `RunEvent::Opened`. A URL that is not a media link is ignored: no
/// other link kind is registered.
pub fn open_all(app: &AppHandle, urls: &[url::Url]) {
    for url in urls {
        open(app, url);
    }
}

fn open(app: &AppHandle, url: &url::Url) {
    let link = match MediaLink::parse(&link_text(url)) {
        Ok(link) => link,
        Err(error) => {
            // The error names the link's form, never its folder.
            tracing::warn!(error.kind = "media_link.invalid", exception.message = %error, "a media link did not parse");
            return;
        }
    };
    let calls_dir = app.state::<DesktopState>().dirs().call_media();
    if !link.path_in(&calls_dir).exists() {
        // The window still opens: the meeting page says that the media is not on this Mac.
        crate::log::warn(
            "media_link.target_missing",
            "a media link's file or folder is not on this Mac",
        );
    }
    crate::windows::open_main(
        app,
        MainTarget::Call {
            folder_name: CallFolderName::from(&link),
            at_ms: start_at_ms(url),
        },
    );
}

// `MediaLink::parse` reads the folder and the target only, so the start time comes off first.
fn link_text(url: &url::Url) -> String {
    let mut bare = url.clone();
    bare.set_query(None);
    bare.set_fragment(None);
    bare.into()
}

/// Where the player starts, from `?at_ms=<ms>`, `?t=<seconds>` or `#t=<seconds>`. A link with
/// none of them, or with a value that is not a whole number, starts at 0.
fn start_at_ms(url: &url::Url) -> u32 {
    let fragment_pairs = url::form_urlencoded::parse(url.fragment().unwrap_or_default().as_bytes());
    url.query_pairs()
        .chain(fragment_pairs)
        .find_map(|(name, value)| match name.as_ref() {
            "at_ms" => value.parse::<u32>().ok(),
            "t" => value
                .parse::<u32>()
                .ok()
                .map(|at_s| at_s.saturating_mul(1000)),
            _ => None,
        })
        .unwrap_or(0)
}
