//! Opens `lifefs://call/...` and `meetingcapture://call/...` links from a note. macOS hands the
//! URL to the running app; the app opens the main window on the call, in the player, on the file
//! the link names. The schemes are registered in `Info.plist`, which only a bundled app has:
//! `just install-dev` builds and installs one for a dev build.
//!
//! Any web page can open such a link, so a link takes focus only for a call this Mac or the
//! server knows.

use std::sync::{Mutex, PoisonError};

use lifefs_core::MediaLink;
use tauri::{AppHandle, Manager as _};

use crate::DesktopState;
use crate::main_view_ids::CallFolderName;
use crate::server::{ServerClient, ServerError};
use crate::windows::MainTarget;

/// Whether links can open yet. macOS may hand over the link that launched the app before the
/// app's setup has run, so links wait until setup is done.
#[derive(Debug, Clone, PartialEq, Eq)]
enum LinkGate {
    Starting { held: Vec<url::Url> },
    Ready,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum LinkEvent {
    Opened(Vec<url::Url>),
    SetupDone,
}

/// The next gate and the links to open now. Every pair is legal:
///
/// | From | Event | To | Opens |
/// |---|---|---|---|
/// | Starting | Opened | Starting | nothing, the links are held |
/// | Starting | SetupDone | Ready | the held links |
/// | Ready | Opened | Ready | the links |
/// | Ready | SetupDone | Ready | nothing |
fn step(gate: LinkGate, event: LinkEvent) -> (LinkGate, Vec<url::Url>) {
    match (gate, event) {
        (LinkGate::Starting { mut held }, LinkEvent::Opened(urls)) => {
            held.extend(urls);
            (LinkGate::Starting { held }, Vec::new())
        }
        (LinkGate::Starting { held }, LinkEvent::SetupDone) => (LinkGate::Ready, held),
        (LinkGate::Ready, LinkEvent::Opened(urls)) => (LinkGate::Ready, urls),
        (LinkGate::Ready, LinkEvent::SetupDone) => (LinkGate::Ready, Vec::new()),
    }
}

/// The app's link gate, managed state.
#[derive(Debug)]
pub struct OpenedLinks(Mutex<LinkGate>);

impl Default for OpenedLinks {
    fn default() -> Self {
        Self(Mutex::new(LinkGate::Starting { held: Vec::new() }))
    }
}

impl OpenedLinks {
    fn apply(&self, event: LinkEvent) -> Vec<url::Url> {
        let mut gate = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let (next, to_open) = step(gate.clone(), event);
        *gate = next;
        to_open
    }
}

/// Handles the URLs of one `RunEvent::Opened`. A URL that is not a media link is ignored: no
/// other link kind is registered.
pub fn open_all(app: &AppHandle, urls: &[url::Url]) {
    let to_open = app
        .state::<OpenedLinks>()
        .apply(LinkEvent::Opened(urls.to_vec()));
    for url in &to_open {
        open(app, url);
    }
}

/// Opens the links that arrived before setup. Called on `RunEvent::Ready`.
pub fn on_ready(app: &AppHandle) {
    for url in &app.state::<OpenedLinks>().apply(LinkEvent::SetupDone) {
        open(app, url);
    }
}

fn open(app: &AppHandle, url: &url::Url) {
    let Ok(link) = MediaLink::parse(&link_text(url)) else {
        crate::warn_limit::warn("media_link.invalid", "a media link did not parse");
        return;
    };
    let target = MainTarget::Call {
        folder_name: CallFolderName::from(&link),
        media: link.target.into(),
        at_ms: start_at_ms(url),
    };
    let state = app.state::<DesktopState>();
    // A folder whose file is gone, such as purged media, still opens: the meeting page says so.
    // The media protocol refuses a symlinked folder, so one does not count as on this Mac.
    let is_on_this_mac = std::fs::symlink_metadata(link.folder_in(&state.dirs().call_media()))
        .is_ok_and(|metadata| metadata.is_dir());
    if is_on_this_mac {
        crate::windows::open_main(app, target);
        return;
    }
    // The media is not on this Mac; the window opens only when the server has the call, where
    // the meeting page says that its media is elsewhere.
    let (app, server) = (app.clone(), state.server());
    tauri::async_runtime::spawn(async move {
        match is_call_on_server(&server, &link).await {
            Ok(()) => crate::windows::open_main(&app, target),
            Err(error) => crate::warn_limit::warn(
                unknown_call_kind(&error),
                "a media link names a call neither this Mac nor the server has; no window opened",
            ),
        }
    });
}

async fn is_call_on_server(server: &ServerClient, link: &MediaLink) -> Result<(), ServerError> {
    // A folder name is ASCII letters, digits, '.', '_' and '-', so it needs no escaping.
    let path = format!("/meetings/by-call-folder/{}", link.folder_name());
    ServerClient::send(server.request(reqwest::Method::GET, &path)?).await?;
    Ok(())
}

fn unknown_call_kind(error: &ServerError) -> &'static str {
    match error {
        ServerError::Status(reqwest::StatusCode::NOT_FOUND) => "media_link.call_unknown",
        ServerError::Transport(_)
        | ServerError::Refused(_)
        | ServerError::Status(_)
        | ServerError::Reply(_)
        | ServerError::NoToken
        | ServerError::TokenFileExposed => error.kind(),
    }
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
