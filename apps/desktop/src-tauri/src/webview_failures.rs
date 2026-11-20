//! A failure the main window's page met that only the page sees: the log line goes through Rust,
//! because the page has no log sink of its own. The webview names one closed kind, never text, so
//! no content reaches the log.

use serde::Deserialize;

/// What failed in the page.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum WebviewFailure {
    /// The server refused to cancel an Ask turn.
    CancelRefused,
    /// The media element refused `play()`.
    PlayRefused,
    /// A screen threw while rendering and the crash boundary took its place.
    ScreenCrashed,
    /// `take_pending_main_view` failed, so the window opened on its default view.
    PendingViewUnread,
}

/// Logs `failure` with its `error.kind`.
#[tauri::command]
#[specta::specta]
pub fn report_webview_failure(failure: WebviewFailure) {
    let (kind, what) = match failure {
        WebviewFailure::CancelRefused => (
            "webview.cancel_refused",
            "the server refused to cancel an Ask turn",
        ),
        WebviewFailure::PlayRefused => ("webview.play_refused", "the player refused to start"),
        WebviewFailure::ScreenCrashed => (
            "webview.screen_crashed",
            "a main window screen crashed and shows its fallback",
        ),
        WebviewFailure::PendingViewUnread => (
            "webview.pending_view_unread",
            "the main window could not read the view it was asked to open",
        ),
    };
    crate::log::warn(kind, what);
}
