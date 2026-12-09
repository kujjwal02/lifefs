//! The menu's "Overwrite my edits": a native confirm, then `POST /meetings/{id}/reprocess` with
//! `discard_edits: true` (decision 141). The menu shows the row only for a note whose newest
//! render the owner's edits refused.

use std::time::Duration;

use reqwest::StatusCode;
use tauri::{AppHandle, Manager as _};
use tauri_plugin_dialog::{
    DialogExt as _, MessageDialogButtons, MessageDialogKind, MessageDialogResult,
};
use tracing::{Instrument as _, Span};

use crate::main_view_ids::MeetingId;
use crate::notifications::{self, NoteAlert};
use crate::server::{ServerClient, ServerError};
use crate::server_replies::MeetingReprocess;
use crate::tray::model::EditOverwrite;
use crate::tray::{self, Rebuild};
use crate::{DesktopState, job_retry, server_watch};

const MESSAGE: &str = "lifefs writes this note again and replaces your edits to the sections it \
                       writes. Corrections you made in lifefs stay.";
const OVERWRITE: &str = "Overwrite";
/// `NSAlert` gives Escape to a button titled "Cancel" and Return to the first button, which this
/// one is, so both keys keep the edits.
const CANCEL: &str = "Cancel";
/// A reprocess may run the summary model again when no stored summary fits, which takes far
/// longer than the client's 10 s default.
const REPROCESS_TIMEOUT: Duration = Duration::from_secs(300);

/// The owner's answer to the confirm.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OverwriteChoice {
    Overwrite,
    Keep,
}

impl OverwriteChoice {
    /// Only a press on Overwrite overwrites: Return, Escape and a closed dialog keep the edits.
    fn of(answer: &MessageDialogResult) -> Self {
        match answer {
            MessageDialogResult::Custom(label) if label == OVERWRITE => Self::Overwrite,
            MessageDialogResult::Custom(_)
            | MessageDialogResult::Yes
            | MessageDialogResult::No
            | MessageDialogResult::Ok
            | MessageDialogResult::Cancel => Self::Keep,
        }
    }
}

/// Asks the owner, then overwrites. The title names the note, since the row opens from a list
/// of several. The dialog does not block the main thread, which a menu rebuild waits for.
pub fn confirm(app: &AppHandle, span: Span, meeting_id: MeetingId, meeting_title: &str) {
    let answer_app = app.clone();
    let title = meeting_title.to_owned();
    // Cancel comes first, so it is the default button: a destructive confirm must not
    // overwrite on Return.
    app.dialog()
        .message(MESSAGE)
        .title(format!("Overwrite your edits to {meeting_title}?"))
        .kind(MessageDialogKind::Warning)
        .buttons(MessageDialogButtons::OkCancelCustom(
            CANCEL.to_owned(),
            OVERWRITE.to_owned(),
        ))
        .show_with_result(move |answer| match OverwriteChoice::of(&answer) {
            OverwriteChoice::Overwrite => {
                tauri::async_runtime::spawn(
                    overwrite(answer_app, meeting_id, title).instrument(span),
                );
            }
            OverwriteChoice::Keep => {}
        });
}

/// How the server answered the reprocess.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OverwriteAnswer {
    Written,
    /// 409: the note's newest render is no longer one the edits refused (decision 141), so the
    /// note changed after the menu offered the row.
    Refused,
    Failed,
}

impl OverwriteAnswer {
    const fn of(sent: &Result<(), ServerError>) -> Self {
        match sent {
            Ok(()) => Self::Written,
            Err(ServerError::Status(StatusCode::CONFLICT)) => Self::Refused,
            Err(
                ServerError::Transport(_)
                | ServerError::Refused(_)
                | ServerError::Status(_)
                | ServerError::Reply(_)
                | ServerError::NoToken
                | ServerError::TokenFileExposed,
            ) => Self::Failed,
        }
    }

    /// The notice for an overwrite that did not happen. The press came from a menu that has
    /// closed, so only a notification can tell the owner. A click opens the note.
    fn notice(self, meeting_id: &MeetingId, meeting_title: &str) -> Option<NoteAlert> {
        let body = match self {
            Self::Written => return None,
            Self::Refused => format!("{meeting_title}: the note changed. Open it to check."),
            Self::Failed => format!(
                "{meeting_title}: the server did not write the note. Choose Overwrite my edits \
                 under the note in Recent notes in the lifefs menu to try again."
            ),
        };
        Some(NoteAlert {
            title: "Note not overwritten".to_owned(),
            body,
            click_target: meeting_id.as_str().to_owned(),
        })
    }
}

/// Shows the press in the menu, sends the reprocess, then reads the jobs and the notes again.
/// The menu shows "Overwriting…" until the poll shows the note written; a refusal or a failure
/// stays in the note's submenu and sends a notification.
async fn overwrite(app: AppHandle, meeting_id: MeetingId, meeting_title: String) {
    tray::update(&app, Rebuild::WhenChanged, |state| {
        state.show_edit_overwrite(meeting_id.clone(), EditOverwrite::Sent);
    });
    let server = app.state::<DesktopState>().server();
    let path = format!("/meetings/{}/reprocess", meeting_id.as_str());
    let sent = match server.request(reqwest::Method::POST, &path) {
        Ok(request) => ServerClient::send(
            request
                .json(&MeetingReprocess {
                    discard_edits: true,
                })
                .timeout(REPROCESS_TIMEOUT),
        )
        .await
        .map(drop),
        Err(error) => Err(error),
    };
    let answer = OverwriteAnswer::of(&sent);
    match &sent {
        Ok(()) => tracing::info!("the menu overwrote a note's edits"),
        Err(error) => crate::log::warn(error.kind(), "the note's edits were not overwritten"),
    }
    let not_written = match answer {
        OverwriteAnswer::Written => None,
        OverwriteAnswer::Refused => Some(EditOverwrite::Refused),
        OverwriteAnswer::Failed => Some(EditOverwrite::Failed),
    };
    if let Some(shown) = not_written {
        tray::update(&app, Rebuild::WhenChanged, |state| {
            state.show_edit_overwrite(meeting_id.clone(), shown);
        });
    }
    if let Some(notice) = answer.notice(&meeting_id, &meeting_title) {
        // A failed submission is logged inside `send`; the submenu still shows the failure.
        notifications::send(&app, notice).await.ok();
    }
    job_retry::show_failed(&app, &server).await;
    server_watch::refresh(&app).await;
    // The read above normally clears a written note's press. A failed read would keep
    // "Overwriting…" with no request left to end it.
    match answer {
        OverwriteAnswer::Written => tray::update(&app, Rebuild::WhenChanged, |state| {
            state.clear_edit_overwrite(&meeting_id);
        }),
        OverwriteAnswer::Refused | OverwriteAnswer::Failed => {}
    }
}
