//! The one notice a menu Stop gives: whether this Mac stopped recording, and whether the server
//! recorded the Stop. A click opens the menu, whose rows say the same until the server records it.

use lifefs_core::SourceKind;

use super::MacStop;
use super::server_stop::ServerStop;
use crate::notifications::{CAPTURE_ALERT_ID, NoteAlert};

const UNTITLED_CALL: &str = "Untitled call";

/// What the Stop's notice knows of the server when it is sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ServerHeard {
    /// The delivery tried this Stop within the notice's wait, and it stands here.
    Tried(ServerStop),
    /// The delivery had not tried this Stop by the notice's wait: the server is slow, or another
    /// delivery held the line.
    NotYet,
}

pub(super) fn of_stop(
    title: Option<&str>,
    source: SourceKind,
    mac: MacStop,
    server: ServerHeard,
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

fn stopped_body(title: &str, server: ServerHeard) -> String {
    let server = match server {
        ServerHeard::Tried(server) => server,
        ServerHeard::NotYet => {
            return format!(
                "{title}: stopped on this Mac. The server has not recorded the Stop yet; lifefs \
                 sends it until it does."
            );
        }
    };
    match server {
        ServerStop::Recorded => format!("{title}: nothing after the Stop is kept."),
        // No answer, or a session whose lines the server has not received yet.
        ServerStop::Owed { faults: 0, .. } => format!(
            "{title}: stopped on this Mac. The server has not recorded the Stop yet; lifefs sends \
             it again when the server answers."
        ),
        ServerStop::Owed { .. } => format!(
            "{title}: stopped on this Mac. The server answered with an error; lifefs tries again \
             later."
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
