//! Opens `lifefs://call/...` and `meetingcapture://call/...` links from a note. macOS hands the
//! URL to the running app; the app opens the main window on the call, in the player, on the file
//! the link names. The schemes are registered in `Info.plist`, which only a bundled app has:
//! `just install-dev` builds and installs one for a dev build.
//!
//! Any web page can open such a link, so a link takes focus only for a call this Mac or the
//! server knows.

use std::path::Path;
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use lifefs_core::{MediaLink, MediaTarget, Stem};
use tauri::{AppHandle, Manager as _};
use tauri_plugin_opener::OpenerExt as _;

use crate::DesktopState;
use crate::main_view_ids::CallFolderName;
use crate::notifications::{self, CAPTURE_ALERT_ID, NoteAlert};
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

/// A link the launch read and the open-URL event both deliver opens once. Within this time, the
/// same link again counts as that one delivery.
const REPEAT_WINDOW: Duration = Duration::from_secs(2);

/// The link opened last, if any.
#[derive(Debug, Clone, PartialEq, Eq)]
enum RepeatGuard {
    NothingOpened,
    Opened { url: String, at: Instant },
}

/// The next guard and whether `url` opens now. A link within [`REPEAT_WINDOW`] of the same link
/// does not open and does not extend the window.
fn admit(guard: RepeatGuard, url: &str, now: Instant) -> (RepeatGuard, bool) {
    match guard {
        RepeatGuard::Opened { url: last, at }
            if last == url && now.saturating_duration_since(at) < REPEAT_WINDOW =>
        {
            (RepeatGuard::Opened { url: last, at }, false)
        }
        RepeatGuard::NothingOpened | RepeatGuard::Opened { .. } => (
            RepeatGuard::Opened {
                url: url.to_owned(),
                at: now,
            },
            true,
        ),
    }
}

/// The app's link gate and repeat guard, managed state.
#[derive(Debug)]
pub struct OpenedLinks {
    gate: Mutex<LinkGate>,
    repeats: Mutex<RepeatGuard>,
}

impl Default for OpenedLinks {
    fn default() -> Self {
        Self {
            gate: Mutex::new(LinkGate::Starting { held: Vec::new() }),
            repeats: Mutex::new(RepeatGuard::NothingOpened),
        }
    }
}

impl OpenedLinks {
    fn apply(&self, event: LinkEvent) -> Vec<url::Url> {
        let mut gate = self.gate.lock().unwrap_or_else(PoisonError::into_inner);
        let (next, to_open) = step(gate.clone(), event);
        *gate = next;
        to_open
    }

    fn is_repeat(&self, url: &url::Url) -> bool {
        let mut guard = self.repeats.lock().unwrap_or_else(PoisonError::into_inner);
        let (next, is_new) = admit(guard.clone(), url.as_str(), Instant::now());
        *guard = next;
        !is_new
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
    if app.state::<OpenedLinks>().is_repeat(url) {
        return;
    }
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
    // The media protocol refuses a symlinked folder, so one does not count as on this Mac.
    let folder = link.folder_in(&state.dirs().call_media());
    let is_on_this_mac =
        std::fs::symlink_metadata(&folder).is_ok_and(|metadata| metadata.is_dir());
    if is_on_this_mac {
        // The player cannot play a file that is gone, so the call folder opens in the file
        // manager and a notice says why.
        match missing_file_reason(&folder, link.target) {
            Some(reason) => show_folder_instead(app, &folder, reason),
            None => crate::windows::open_main(app, target),
        }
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

/// Why the file a link names is not in the call folder, or `None` when it is there. A purge
/// removes the video and keeps the stems, so the reason names the file that is gone.
fn missing_file_reason(folder: &Path, target: MediaTarget) -> Option<&'static str> {
    let (file_name, reason) = match target {
        MediaTarget::Video => ("call.mp4".to_owned(), "The video file is missing."),
        MediaTarget::Stem { number, stem } => (
            format!("{number:03}-{}.wav", stem_file_side(stem)),
            "That audio file is missing.",
        ),
        MediaTarget::Folder => return None,
    };
    let is_file = std::fs::symlink_metadata(folder.join(file_name))
        .is_ok_and(|metadata| metadata.is_file());
    (!is_file).then_some(reason)
}

// The stem writer names the local side `mic` in file names.
const fn stem_file_side(stem: Stem) -> &'static str {
    match stem {
        Stem::Local => "mic",
        Stem::Remote => "remote",
    }
}

fn show_folder_instead(app: &AppHandle, folder: &Path, reason: &'static str) {
    crate::log::warn(
        "media_link.file_missing",
        "a media link names a file the call folder lacks; opening the folder",
    );
    let alerted = app.clone();
    tauri::async_runtime::spawn(async move {
        let alert = NoteAlert {
            title: "Recording file not found".to_owned(),
            body: format!("{reason} The call folder is open instead."),
            click_target: CAPTURE_ALERT_ID.to_owned(),
        };
        if let Err(error) = notifications::send(&alerted, alert).await {
            crate::log::warn(error.kind(), "the missing file notice was not accepted");
        }
    });
    if let Err(error) = app
        .opener()
        .open_path(folder.display().to_string(), None::<&str>)
    {
        crate::log::warn(
            crate::opener_failure::opener_failure(&error),
            "the call folder did not open",
        );
    }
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
