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
use crate::server::{self, ServerError};
use crate::server_replies::{MeetingReprocess, ReprocessRefusal, ReprocessRefused};
use crate::tray::model::{EditOverwrite, OverwriteRefusal};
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
#[derive(Debug, Clone, PartialEq, Eq)]
enum OverwriteAnswer {
    Written,
    /// 409, with the server's closed cause and its sentence.
    Refused(OverwriteRefusal, String),
    Failed,
}

impl OverwriteRefusal {
    const fn of(refusal: ReprocessRefusal) -> Self {
        match refusal {
            ReprocessRefusal::JobsPending | ReprocessRefusal::AlreadyRunning => Self::Busy,
            // Both mean the note the menu offered is not the note the server holds now.
            ReprocessRefusal::InputChanged | ReprocessRefusal::OverwriteNotRefused => {
                Self::NoteChanged
            }
            ReprocessRefusal::NoTranscript => Self::NoTranscript,
            ReprocessRefusal::NoNotesFolder => Self::NoNotesFolder,
            ReprocessRefusal::NeedsUser => Self::NeedsYou,
        }
    }
}

impl OverwriteAnswer {
    fn of(sent: &Result<Option<ReprocessRefused>, ServerError>) -> Self {
        match sent {
            Ok(None) => Self::Written,
            Ok(Some(refused)) => Self::Refused(
                OverwriteRefusal::of(refused.refusal),
                refused.message.clone(),
            ),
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
    fn notice(&self, meeting_id: &MeetingId, meeting_title: &str) -> Option<NoteAlert> {
        let body = match self {
            Self::Written => return None,
            Self::Refused(OverwriteRefusal::Busy, _) => format!(
                "{meeting_title}: lifefs is still working on this note. Try again when it is done."
            ),
            Self::Refused(OverwriteRefusal::NoteChanged, _) => {
                format!("{meeting_title}: the note changed. Open it to check.")
            }
            Self::Refused(OverwriteRefusal::NoTranscript, _) => {
                format!("{meeting_title}: the meeting has no transcript to write the note from.")
            }
            Self::Refused(OverwriteRefusal::NoNotesFolder, _) => {
                format!("{meeting_title}: no notes folder is set. Choose one in Settings.")
            }
            // The server's sentence is fixed per fault and holds no note content.
            Self::Refused(OverwriteRefusal::NeedsYou, sentence) => {
                format!("{meeting_title}: fix this, then try again: {sentence}")
            }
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

/// Sends the reprocess. A 409 body names its cause, so the menu can tell a busy meeting from a
/// changed note.
async fn send_reprocess(
    request: reqwest::RequestBuilder,
) -> Result<Option<ReprocessRefused>, ServerError> {
    let response = request.send().await.map_err(ServerError::Transport)?;
    match response.status() {
        status if status.is_success() => Ok(None),
        StatusCode::CONFLICT => response
            .json::<ReprocessRefused>()
            .await
            .map(Some)
            .map_err(ServerError::Reply),
        status => Err(server::status_error(status)),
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
        Ok(request) => {
            send_reprocess(
                request
                    .json(&MeetingReprocess {
                        discard_edits: true,
                    })
                    .timeout(REPROCESS_TIMEOUT),
            )
            .await
        }
        Err(error) => Err(error),
    };
    let answer = OverwriteAnswer::of(&sent);
    match &sent {
        Ok(None) => tracing::info!("the menu overwrote a note's edits"),
        Ok(Some(_)) => crate::log::warn("server.conflict", "the server refused the overwrite"),
        Err(error) => crate::log::warn(error.kind(), "the note's edits were not overwritten"),
    }
    let not_written = match &answer {
        OverwriteAnswer::Written => None,
        OverwriteAnswer::Refused(refusal, _) => Some(EditOverwrite::Refused(*refusal)),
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
    // The next poll drops "Overwriting…" once the note no longer reads as refused for edits; a
    // failed read is retried by the poll itself, so no request is left to end it.
    server_watch::read_soon(&app);
}
