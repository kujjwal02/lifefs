//! The menu's "Overwrite my edits": a native confirm, then `POST /meetings/{id}/reprocess` with
//! `discard_edits: true` (decision 141). The menu shows the row only for a note whose newest
//! render the owner's edits refused.

use std::time::Duration;

use tauri::{AppHandle, Manager as _};
use tauri_plugin_dialog::{
    DialogExt as _, MessageDialogButtons, MessageDialogKind, MessageDialogResult,
};
use tracing::{Instrument as _, Span};

use crate::main_view_ids::MeetingId;
use crate::server::ServerClient;
use crate::server_replies::MeetingReprocess;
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
                tauri::async_runtime::spawn(overwrite(answer_app, meeting_id).instrument(span));
            }
            OverwriteChoice::Keep => {}
        });
}

/// Sends the reprocess, then reads the jobs and the notes again, so the row goes once the note
/// is written. A job of the meeting that started meanwhile answers 409, and the row stays.
async fn overwrite(app: AppHandle, meeting_id: MeetingId) {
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
    match sent {
        Ok(()) => tracing::info!("the menu overwrote a note's edits"),
        Err(error) => crate::log::warn(error.kind(), "the note's edits were not overwritten"),
    }
    job_retry::show_failed(&app, &server).await;
    server_watch::refresh(&app).await;
}
