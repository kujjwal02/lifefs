//! The menu's "Overwrite my edits": a native confirm, then `POST /meetings/{id}/reprocess` with
//! `discard_edits: true` (decision 141). The menu shows the row only for a note whose newest
//! render the owner's edits refused.

use std::time::Duration;

use tauri::{AppHandle, Manager as _};
use tauri_plugin_dialog::{DialogExt as _, MessageDialogButtons, MessageDialogKind};
use tracing::{Instrument as _, Span};

use crate::main_view_ids::MeetingId;
use crate::server::ServerClient;
use crate::server_replies::MeetingReprocess;
use crate::{DesktopState, job_retry, server_watch};

const TITLE: &str = "Overwrite your edits?";
const MESSAGE: &str = "lifefs writes this note again and replaces the text you changed by hand \
                       in its sections. Corrections you made in lifefs stay.";
const OVERWRITE: &str = "Overwrite";
const KEEP: &str = "Keep my edits";
/// A reprocess may run the summary model again when no stored summary fits, which takes far
/// longer than the client's 10 s default.
const REPROCESS_TIMEOUT: Duration = Duration::from_secs(300);

/// Asks the owner, then overwrites. The dialog does not block the main thread, which a menu
/// rebuild waits for.
pub fn confirm(app: &AppHandle, span: Span, meeting_id: MeetingId) {
    let answer_app = app.clone();
    app.dialog()
        .message(MESSAGE)
        .title(TITLE)
        .kind(MessageDialogKind::Warning)
        .buttons(MessageDialogButtons::OkCancelCustom(
            OVERWRITE.to_owned(),
            KEEP.to_owned(),
        ))
        .show(move |is_overwrite_chosen| {
            if is_overwrite_chosen {
                tauri::async_runtime::spawn(overwrite(answer_app, meeting_id).instrument(span));
            }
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
