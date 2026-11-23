//! The accessibility calls the reader makes, from the `lifefs-accessibility` adapter crate.

pub(crate) use lifefs_accessibility::{
    AxFailure, Element, RunningApp as SlackProcess, ask_for_trust, is_trusted,
};

const SLACK_BUNDLE_ID: &str = "com.tinyspeck.slackmacgap";

pub(crate) fn find_slack() -> Option<SlackProcess> {
    lifefs_accessibility::running_app(SLACK_BUNDLE_ID)
}
