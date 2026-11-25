//! Slack as the reader sees it: its process and its windows, read through the
//! `lifefs-accessibility` adapter crate.

pub(crate) use lifefs_accessibility::{
    AxFailure, Element, RunningApp as SlackProcess, ask_for_trust, is_trusted,
};

const SLACK_BUNDLE_ID: &str = "com.tinyspeck.slackmacgap";

/// What one look at Slack found.
pub(crate) enum SlackNow {
    /// Slack quit, crashed or is updating.
    NotRunning,
    /// Slack runs, but did not answer the read of its windows.
    Unread(AxFailure),
    Windows {
        slack: SlackProcess,
        windows: Vec<Element>,
    },
}

/// Finds Slack and lists its windows.
pub(crate) fn slack_now() -> SlackNow {
    let Some(slack) = lifefs_accessibility::running_app(SLACK_BUNDLE_ID) else {
        return SlackNow::NotRunning;
    };
    let app = match Element::application(slack.pid) {
        Ok(app) => app,
        Err(failure) => return SlackNow::Unread(failure),
    };
    // Slack is Electron, which builds its tree only for a client that asks.
    if let Err(failure) = app.enable_manual_accessibility() {
        return SlackNow::Unread(failure);
    }
    match app.windows() {
        Ok(windows) => SlackNow::Windows { slack, windows },
        Err(failure) => SlackNow::Unread(failure),
    }
}
