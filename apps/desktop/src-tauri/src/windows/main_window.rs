//! The main window: the view it opens on, and the one origin it may load pages from.

use std::sync::{Mutex, PoisonError};

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager as _, WebviewWindowBuilder};
use tauri_specta::Event as _;

use super::{MAIN, focus, hide_tray, page};
use crate::main_view_ids::{CallFolderName, MeetingId, PlayedMedia, StemSide};

/// What the main window shows. A media link names a call folder; the page finds its meeting.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(tag = "view", rename_all = "snake_case")]
pub enum MainTarget {
    Today,
    Meetings,
    People,
    Meeting {
        meeting_id: MeetingId,
        at_ms: u32,
    },
    Call {
        folder_name: CallFolderName,
        media: PlayedMedia,
        at_ms: u32,
    },
}

/// The view the main window was last asked to show and has not read yet. An event sent while the
/// page loads has no listener, so the page reads its target from here when it mounts and on
/// each `ShowMainView`.
#[derive(Default)]
pub struct PendingMainView(Mutex<Option<MainTarget>>);

impl PendingMainView {
    fn set(&self, target: MainTarget) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = Some(target);
    }

    /// The pending target, which is then no longer pending.
    pub fn take(&self) -> Option<MainTarget> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).take()
    }
}

/// Asks an open main window to show a view.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type, tauri_specta::Event)]
pub struct ShowMainView {
    pub target: MainTarget,
}

/// The query the main window's page reads its first view from. Ids and folder names go through
/// the URL serialiser, so a name with `&` or a space stays one value.
fn main_query(target: &MainTarget) -> String {
    let mut query = url::form_urlencoded::Serializer::new(String::new());
    match target {
        MainTarget::Today => query.append_pair("view", "today"),
        MainTarget::Meetings => query.append_pair("view", "meetings"),
        MainTarget::People => query.append_pair("view", "people"),
        MainTarget::Meeting { meeting_id, at_ms } => query
            .append_pair("view", "meeting")
            .append_pair("meeting", meeting_id.as_str())
            .append_pair("at", &at_ms.to_string()),
        MainTarget::Call {
            folder_name,
            media,
            at_ms,
        } => {
            query
                .append_pair("view", "call")
                .append_pair("folder", folder_name.as_str())
                .append_pair("at", &at_ms.to_string());
            append_media(&mut query, *media)
        }
    };
    format!("&{}", query.finish())
}

/// `media=video`, `media=folder`, or `media=stem&segment=<n>&side=local|remote`.
fn append_media<'query, 'encoding>(
    query: &'query mut url::form_urlencoded::Serializer<'encoding, String>,
    media: PlayedMedia,
) -> &'query mut url::form_urlencoded::Serializer<'encoding, String> {
    match media {
        PlayedMedia::Video => query.append_pair("media", "video"),
        PlayedMedia::Folder => query.append_pair("media", "folder"),
        PlayedMedia::Stem { segment, side } => query
            .append_pair("media", "stem")
            .append_pair("segment", &segment.to_string())
            .append_pair(
                "side",
                match side {
                    StemSide::Local => "local",
                    StemSide::Remote => "remote",
                },
            ),
    }
}

/// Opens the main window on a view, or brings the open window forward on it.
pub fn open_main(app: &AppHandle, target: MainTarget) {
    hide_tray(app);
    // Stored before the event: a page that is still loading reads it when it mounts.
    app.state::<PendingMainView>().set(target.clone());
    if let Some(window) = app.get_webview_window(MAIN) {
        show_in_open_window(app, &window, target);
        return;
    }
    let built = WebviewWindowBuilder::new(app, MAIN, page(MAIN, &main_query(&target)))
        .title("lifefs")
        .inner_size(1180.0, 760.0)
        .min_inner_size(860.0, 540.0)
        .center()
        // The media protocol trusts the main window by label, so the window must never hold a
        // page from another origin.
        .on_navigation({
            let app = app.clone();
            move |url| {
                let is_app_page = is_app_origin(&app, url);
                if !is_app_page {
                    crate::warn_limit::warn(
                        "window.navigation_refused",
                        "the main window refused to load a page from another origin",
                    );
                }
                is_app_page
            }
        })
        .build();
    match built {
        Ok(window) => focus(app, &window),
        // A second `open_main` built the window first; that window takes this target.
        // The error's text may hold the page URL, which names the call, so it stays out of the log.
        Err(_) => {
            if let Some(window) = app.get_webview_window(MAIN) {
                show_in_open_window(app, &window, target);
            } else {
                tracing::error!(
                    error.kind = "window.create_failed",
                    "could not open a window"
                );
            }
        }
    }
}

fn show_in_open_window(app: &AppHandle, window: &tauri::WebviewWindow, target: MainTarget) {
    if (ShowMainView { target }).emit_to(app, MAIN).is_err() {
        tracing::debug!(
            error.kind = "window.event_failed",
            "could not switch the main window's view"
        );
    }
    focus(app, window);
}

/// Whether a URL is a page of this app: `tauri://localhost`, or the dev server in a debug build.
pub fn is_app_origin(app: &AppHandle, url: &url::Url) -> bool {
    let is_bundled_page = url.scheme() == "tauri" && url.host_str() == Some("localhost");
    let is_dev_page = cfg!(debug_assertions)
        && app.config().build.dev_url.as_ref().is_some_and(|dev_url| {
            url.scheme() == dev_url.scheme()
                && url.host_str() == dev_url.host_str()
                && url.port_or_known_default() == dev_url.port_or_known_default()
        });
    is_bundled_page || is_dev_page
}
