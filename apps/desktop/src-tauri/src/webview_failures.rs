//! A failure a window's page met that only the page sees: the log line goes through Rust,
//! because the page has no log sink of its own. Every window holds the grant. The webview names one closed kind, never text, so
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
    /// A recording that only Drive keeps did not start streaming: the server gave no ticket, or
    /// the server is not on this Mac. The player shows the Drive notice.
    StreamUnavailable,
    /// A streamed recording failed again on a new ticket, so the player stopped and shows the
    /// Drive notice.
    StreamStopped,
    /// The server refused or did not answer a stream ticket's renewal; the player asks a new one.
    StreamRenewalFailed,
    /// The webview's Intl lacks the zone the app sent, so the window shows UTC while the menu
    /// shows the zone.
    TimeZoneUnknown,
    /// `desktop_preferences` failed, so the window shows UTC until the next `TimeZoneChanged`.
    TimeZoneUnread,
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
        WebviewFailure::StreamUnavailable => (
            "webview.stream_unavailable",
            "a recording on Drive did not start streaming",
        ),
        WebviewFailure::StreamStopped => (
            "webview.stream_stopped",
            "a streamed recording failed twice and stopped",
        ),
        WebviewFailure::StreamRenewalFailed => (
            "webview.stream_renewal_failed",
            "a stream ticket was not renewed; a new one is asked",
        ),
        WebviewFailure::TimeZoneUnknown => (
            "webview.time_zone_unknown",
            "the webview lacks the app's time zone, so the window shows UTC",
        ),
        WebviewFailure::TimeZoneUnread => (
            "webview.time_zone_unread",
            "the window could not read the app's time zone, so it shows UTC",
        ),
    };
    crate::log::warn(kind, what);
}
