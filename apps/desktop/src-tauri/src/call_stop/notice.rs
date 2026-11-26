//! The one notice a menu Stop gives: whether this Mac stopped recording, and whether the server
//! recorded the Stop. A click opens the menu, whose rows say the same until the server records it.

use lifefs_core::SourceKind;

use super::MacStop;
use super::server_stop::ServerStop;
use crate::notifications::{CAPTURE_ALERT_ID, NoteAlert};

const UNTITLED_CALL: &str = "Untitled call";

pub(super) fn of_stop(
    title: Option<&str>,
    source: SourceKind,
    mac: MacStop,
    server: ServerStop,
) -> NoteAlert {
    let title = title.unwrap_or(UNTITLED_CALL);
    let (heading, body) = match mac {
        MacStop::Stopped => ("Recording stopped", stopped_body(title, server)),
        MacStop::Partly => (
            "Stop did not reach every recorder",
            format!(
                "{title}: part of the call may still record. {}",
                fallback_stop(source)
            ),
        ),
    };
    NoteAlert {
        title: heading.to_owned(),
        body,
        click_target: CAPTURE_ALERT_ID.to_owned(),
    }
}

fn stopped_body(title: &str, server: ServerStop) -> String {
    match server {
        ServerStop::Recorded => format!("{title}: nothing after the Stop is kept."),
        ServerStop::Owed { .. } => format!(
            "{title}: stopped on this Mac. The server did not answer; lifefs sends it the Stop \
             when it does."
        ),
        ServerStop::Refused => format!(
            "{title}: stopped on this Mac. The server did not record the Stop; see the inspector."
        ),
        ServerStop::Resumed => format!("{title}: stopped, then resumed from the menu."),
    }
}

/// What the owner does when the app could not tell a recorder to stop.
const fn fallback_stop(source: SourceKind) -> &'static str {
    match source {
        SourceKind::Meet => "Press Stop in the lifefs Meet popup.",
        SourceKind::SlackHuddle => "Leave the huddle in Slack, or quit lifefs.",
        SourceKind::CallAudio | SourceKind::GoogleCalendar | SourceKind::McLegacy => {
            "Quit lifefs to stop it."
        }
    }
}
