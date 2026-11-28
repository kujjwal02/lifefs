//! The desktop half of the media purge (decision D2). The server marks a call's media due for
//! purge once the desktop setting `media_retention_days` has passed after the call (decision
//! 84), only from `Archived` and only while `media.purge_enabled` is on. This module sends the
//! retention, gets the marked records, deletes the local files of each, and writes a
//! `media_purged` line. A record it keeps gets a `media_purge_kept` line with the reason. The
//! same reply lists the copies to erase, which [`erase`] handles.
//!
//! A record marked for a video purge (decision 112, [`scope`]) has no Drive copy. Its delete
//! takes `call.mp4` alone and needs the owner's switch on, in place of the Drive check; every
//! other check below holds for it too, and its stems must match the manifest, so a video purge
//! never runs on a folder whose stems are gone. It deletes no job record: the stems stay, and
//! the records hold what was heard in them.
//!
//! This module and [`erase`] are the only code in the app that deletes a media file. For the
//! retention, `delete::delete_media` is the only media delete call, and a file is deleted only
//! when all of these hold:
//!
//! - The server listed the record in `POST /media/purge-due`'s `records`, in state `purge_due`
//!   or `purge_kept` with the delete still due.
//! - The record's `media_at` and its last restore are at least the retention period ago by this
//!   Mac's clock too.
//! - The record names the Drive folder of its verified archive (a video purge: the switch is on).
//! - Every path in the manifest is a plain relative path, and no component of it on disk is a
//!   symlink, so nothing outside the call folder is named.
//! - Exactly one call folder of the record's call key holds every manifest file still there as
//!   a regular file with the manifest's size and SHA-256.
//! - Drive holds every manifest file now, in the record's Drive folder, by the receipt the
//!   archive step left in the folder (`ArchiveCheck::verify`, through `verify_call`). A folder
//!   with no receipt, archived before receipts stayed in the folder, gets it built again from
//!   the Drive folder first. A folder the owner trashed on Drive keeps its local copy. A video
//!   purge has no copy to check: the switch, read again under the folder's `archive.lock`,
//!   stands in for it, and a receipt in the folder means a copy landed after the mark, so the
//!   video stays and no line goes (`refuse_landed_copy`).
//! - The folder's desktop job is done, and `close_for_purge` marks it so no run starts again
//!   and writes records after the purge. A video purge waits while the job's speaker step waits
//!   for its models, since that step runs on the stems the video purge keeps.
//! - The purge holds the folder's `archive.lock` from the Drive check to the last delete, so no
//!   archive, restore or erase run works in the folder meanwhile.
//! - The file's name still names the file that was hashed, unchanged, just before the delete.
//!
//! Before the manifest's files, the purge of either scope deletes the `NNN-video` folders of
//! the call through `purge_video_fragments`: a lifefs manifest lists no fragment, and a
//! fragment is video. A folder `call.mp4` does not fully hold has frames no verified Drive copy
//! holds, so it stays while the video purge switch is off (decision 126); the switch is read
//! under the `archive.lock`, and the record's manifest the gate verified says what `call.mp4`
//! holds. The fragments go first, so a fragment
//! that stays leaves every manifest file too, and the record the server keeps is still true. A
//! segment folder that holds a link or a folder stops the purge before its first delete
//! (`unsafe_fragment_path`).
//! Anything else skips the record and deletes nothing. A folder where some media files are gone
//! and the rest match, after a run killed mid-delete, has the rest deleted. The finalize record
//! stays in the folder: it is small, it is written only by the finalize run that made the
//! manifest, and it lets a run that was killed between the delete and the outbox write find the
//! folder again and write the line. No call folder is removed.
//!
//! Before the first delete, the folder gets its purge record (`media-purge.json`), so it still
//! says what it held and when the media went. Once the media is gone, the records the desktop
//! job left in the folder go too, through `lifefs_desktop_jobs::delete_job_records`: they hold
//! words, voice vectors and the call language. The line is written only after both deletes.

mod delete;
mod erase;
mod folder_match;
mod gate;
mod plan;
mod report;
pub mod restore;
mod scope;
mod stray_stems;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use jiff::Timestamp;
use lifefs_media_archive::{ArchiveLock, PurgeRecord};
use lifefs_outbox::Outbox;
use lifefs_settings::{DesktopSettings, MediaRetention};
use serde::{Deserialize, Serialize};

use crate::server::{ServerClient, ServerError};
use delete::delete_folder_media;
use erase::{EraseOrder, erase_meetings, erase_voices};
use gate::{FolderLeft, PurgeGate, purge_gate};
use plan::{Kept, PurgeDueRecord, PurgePlan, plan};
use report::{report_kept, report_purged};
use scope::{PurgeScope, VideoPurgeWithoutCopy};
use stray_stems::erase_stray_stems;

/// The retention is counted in days, so a check every six hours is soon enough.
const PURGE_CHECK_INTERVAL: Duration = Duration::from_hours(6);
/// The first check waits until the app has started and the server is likely up.
const FIRST_CHECK_DELAY: Duration = Duration::from_secs(120);

/// Whether `folder` holds its purge record, written now when it does not. A record a killed
/// run wrote stays, with its first purge time.
fn has_purge_record(folder: &Path, record: &PurgeDueRecord) -> bool {
    if PurgeRecord::read(folder).is_some() {
        return true;
    }
    match PurgeRecord::new(Timestamp::now(), record.media_at.timestamp()).write(folder) {
        Ok(()) => true,
        Err(error) => {
            crate::log::warn(
                error.log_fields().error_kind,
                "the purge record could not be written; the call's media stays",
            );
            false
        }
    }
}

/// Purges one record. The line is written only after every delete succeeded, so the server
/// never reads "deleted" for files still on disk, and a failed delete is tried again at the next
/// check.
fn purge_record(
    calls_dir: &Path,
    outbox: &Outbox,
    gate: &PurgeGate,
    record: &PurgeDueRecord,
    retention: MediaRetention,
    settings: &dyn Fn() -> DesktopSettings,
) {
    let video_purge = video_purge_switch(&settings());
    let (folder, media, left, scope) = match plan(calls_dir, record, retention, video_purge) {
        PurgePlan::Delete {
            folder,
            media,
            approved,
        } => {
            let scope = approved.scope();
            (folder, media, FolderLeft::Media { approved }, scope)
        }
        PurgePlan::ReportOnly { folder, scope } => {
            (folder, Vec::new(), FolderLeft::RecordsOnly, scope)
        }
        PurgePlan::Keep(kept) => {
            crate::log::warn(kept.kind(), "a call's media is not purged; its files stay");
            let reason = match kept {
                Kept::NotMarked => None,
                Kept::Refused(reason) => Some(reason),
            };
            report_kept(outbox, record, reason);
            return;
        }
    };
    // Held to the last delete. A run that finds the folder busy tries again at the next check.
    let _lock = match ArchiveLock::take(&folder) {
        Ok(lock) => lock,
        Err(error) => {
            crate::log::warn(
                error.log_fields().error_kind,
                "a call folder is busy or its archive lock failed; its media is not purged now",
            );
            return;
        }
    };
    // The pass may have run for minutes since the list was read; a switch turned off since
    // then keeps the video, and the server's withdrawal ends the mark. The same read decides the
    // fragments `call.mp4` does not hold.
    let switch = video_purge_switch(&settings());
    if scope == PurgeScope::VideoOnly && !switch.is_on() {
        crate::log::debug(
            "media_purge.video_purge_switched_off",
            "the video purge switch went off during the pass; the video stays",
        );
        return;
    }
    if let Err(reason) = gate.opens(&folder, record, &left, scope) {
        report_kept(outbox, record, reason);
        return;
    }
    // A purge record that cannot be written is a fault of this Mac with its own warning.
    if !has_purge_record(&folder, record) {
        return;
    }
    if let Err(reason) = delete_folder_media(&folder, &record.manifest, media, scope, switch) {
        report_kept(outbox, record, reason);
        return;
    }
    if report_purged(outbox, record) {
        log_purged(scope);
    } else {
        crate::log::warn(
            "media_purge.report_failed",
            "the media_purged line was not queued; the next check writes it",
        );
    }
}

/// `purged` after a verified archive; `video_purged` when the video went with no Drive copy and
/// the stems stay.
fn log_purged(scope: PurgeScope) {
    let purged = match scope {
        PurgeScope::AllMedia => lifefs_core::CallMedia::Purged,
        PurgeScope::VideoOnly => lifefs_core::CallMedia::VideoPurged,
    };
    tracing::info!(
        lifecycle.name = "call_media",
        lifecycle.to = <&'static str>::from(purged),
        "deleted a call's local media files"
    );
}

/// The body of `POST /media/purge-due`.
#[derive(Serialize)]
struct PurgeDueRequest {
    retention_days: MediaRetention,
    video_purge_without_drive_copy: bool,
}

/// The reply of `POST /media/purge-due`: the server's `PurgeDueReply`.
#[derive(Deserialize)]
struct PurgeDueReply {
    records: Vec<PurgeDueRecord>,
    erase: Vec<EraseOrder>,
}

async fn purge_due(
    server: &ServerClient,
    retention: MediaRetention,
    video_purge: VideoPurgeWithoutCopy,
) -> Result<PurgeDueReply, ServerError> {
    let request = server
        .request(reqwest::Method::POST, "/media/purge-due")?
        .json(&PurgeDueRequest {
            retention_days: retention,
            video_purge_without_drive_copy: video_purge.is_on(),
        });
    ServerClient::send(request)
        .await?
        .json()
        .await
        .map_err(ServerError::Reply)
}

fn video_purge_switch(settings: &DesktopSettings) -> VideoPurgeWithoutCopy {
    VideoPurgeWithoutCopy::of(settings.media_video_purge_without_drive_copy)
}

/// The current desktop settings, read again during a pass.
type SettingsReader = Arc<dyn Fn() -> DesktopSettings + Send + Sync>;

async fn check_once(
    calls_dir: &Path,
    queue_file: &Path,
    outbox: &Arc<Outbox>,
    server: &ServerClient,
    settings: &SettingsReader,
) {
    let listed_settings = settings();
    let retention = listed_settings.media_retention_days;
    let video_purge = video_purge_switch(&listed_settings);
    let PurgeDueReply { records, erase } = match purge_due(server, retention, video_purge).await {
        Ok(reply) => reply,
        // A reply that does not parse would stop every purge with no other sign.
        Err(error @ ServerError::Reply(_)) => {
            crate::log::warn(error.kind(), "the media purge list did not parse");
            return;
        }
        Err(error) => {
            crate::log::debug(error.kind(), "the media purge list could not be read");
            return;
        }
    };
    if records.is_empty() && erase.is_empty() {
        return;
    }
    let Some(gate) = purge_gate(server, queue_file) else {
        return;
    };
    // The erase goes first: it is the owner's delete, and the retention can wait.
    erase_meetings(calls_dir, outbox, &gate, &erase).await;
    erase_stray_stems(calls_dir, &gate, &erase).await;
    let (calls_dir, outbox) = (calls_dir.to_path_buf(), Arc::clone(outbox));
    let settings = Arc::clone(settings);
    // Hashing a call's video blocks for seconds.
    let purged = tokio::task::spawn_blocking(move || {
        erase_voices(&calls_dir, &erase);
        for record in &records {
            purge_record(&calls_dir, &outbox, &gate, record, retention, &*settings);
        }
    })
    .await;
    if purged.is_err() {
        crate::log::error("media_purge.panicked", "the media purge check panicked");
    }
}

/// Checks the server's purge list after start and then every six hours, for as long as the app
/// runs, and at once on each `retry` (Settings' Retry). `server` gives the current client, so a
/// reconnect is followed, and `settings` the current desktop settings, so a changed
/// `media_retention_days` counts at the next check, and a video purge switch turned off counts
/// before the next video delete. `queue_file` is the desktop job queue.
pub async fn run(
    calls_dir: PathBuf,
    queue_file: PathBuf,
    outbox: Arc<Outbox>,
    server: impl Fn() -> ServerClient + Send + 'static,
    settings: impl Fn() -> DesktopSettings + Send + Sync + 'static,
    retry: Arc<tokio::sync::Notify>,
) {
    let settings: SettingsReader = Arc::new(settings);
    tokio::select! {
        () = tokio::time::sleep(FIRST_CHECK_DELAY) => {}
        () = retry.notified() => {}
    }
    let mut tick = tokio::time::interval(PURGE_CHECK_INTERVAL);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tokio::select! {
            _ = tick.tick() => {}
            () = retry.notified() => {}
        }
        check_once(&calls_dir, &queue_file, &outbox, &server(), &settings).await;
    }
}
