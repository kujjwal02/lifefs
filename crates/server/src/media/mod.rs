//! Call media on the server: one record per call, its manifest, and the purge mark.
//!
//! The media files stay on the Mac. The server holds the record
//! (`lifefs_store::call_media`), which moves only through `lifefs_core::call_media::step`:
//! the desktop's media lines move it at intake, and `POST /media/purge-due` marks a record due
//! for purge with the retention the desktop sends (decision 84). The meeting purge asks for the
//! erase of a purged meeting's media through [`meeting_erase`] (decision 93), and lists an
//! imported meeting's raw call log for the desktop, which reports it gone through
//! [`old_call_log`] (decision 96). [`replay_job`]
//! applies stored lines that came before their call or record. The server never deletes a file;
//! the desktop deletes only what `POST /media/purge-due` lists, in its records or its erase list.

mod erase_list;
mod manifest_view;
mod meeting_erase;
pub(crate) mod old_call_log;
pub mod replay_job;
pub(crate) mod routes;

pub use lifefs_store::call_media::{
    CallMediaCause, CallMediaRecord, CallMediaTransition, DriveConnection, DriveConnectionWrite,
    FinalizedFiles, LocalFiles, MediaErase, MediaLineChange, MediaReplay, PurgeSweep,
};
pub use lifefs_store::voice_redaction::DesktopVoiceErase;
pub use lifefs_store::{OldCallLogErase, OldCallLogReport, StrayStemsErase};

use lifefs_core::call_media::{CallMedia, CallMediaError};
use lifefs_core::{MeetingId, PurgeKept, SourceConnectionEvent};
use lifefs_settings::MediaRetention;

use crate::call_port::{CallId, CallStoreError};
use crate::postgres_store::PostgresStore;

/// What the media routes, the Drive token route and the replay job need from the store.
#[async_trait::async_trait]
pub trait MediaStore: Send + Sync + 'static {
    /// The call's media record. `None` when the desktop reported no finalized media.
    async fn call_media(&self, id: CallId) -> Result<Option<CallMediaRecord>, CallStoreError>;

    /// Marks every record `Archived` whose capture ended, and whose last restore happened,
    /// `retention` ago as due for purge.
    async fn mark_media_purge_due(
        &self,
        retention: MediaRetention,
    ) -> Result<PurgeSweep, CallStoreError>;

    /// The records marked due whose delete the desktop has not reported.
    async fn media_purge_due(&self) -> Result<Vec<CallMediaRecord>, CallStoreError>;

    /// The records whose files the desktop kept at its last purge pass.
    async fn media_purge_kept(&self) -> Result<Vec<CallMediaRecord>, CallStoreError>;

    /// The records of purged meetings whose erase the desktop has not reported.
    async fn media_erase_due(&self) -> Result<Vec<CallMediaRecord>, CallStoreError>;

    /// Every redacted line whose vectors the desktop's copies must lose (decision 58).
    async fn desktop_voice_erases(&self) -> Result<Vec<DesktopVoiceErase>, CallStoreError>;

    /// The raw call logs of purged imported meetings the desktop must delete (decision 96).
    async fn old_call_log_erases(&self) -> Result<Vec<OldCallLogErase>, CallStoreError>;

    /// Records the desktop's report that it deleted `meeting`'s old call log.
    async fn confirm_old_call_log_erased(
        &self,
        meeting: MeetingId,
    ) -> Result<OldCallLogReport, CallStoreError>;

    /// The capture windows of purged meetings' calls that never finalized (decision 97).
    async fn stray_stems_erases(&self) -> Result<Vec<StrayStemsErase>, CallStoreError>;

    /// Every move of the call's media record, oldest first.
    async fn call_media_transitions(
        &self,
        id: CallId,
    ) -> Result<Vec<CallMediaTransition>, CallStoreError>;

    /// Applies again every stored media line its record has not taken.
    async fn replay_media_lines(&self) -> Result<MediaReplay, CallStoreError>;

    /// The Drive connection. `None` before the first Drive token request.
    async fn drive_connection(&self) -> Result<Option<DriveConnection>, CallStoreError>;

    /// Applies one event to the Drive connection of `account`'s grant. `None` when the event
    /// says nothing about a grant with no state yet, and nothing was written.
    async fn apply_drive_event(
        &self,
        account: Option<&str>,
        event: &SourceConnectionEvent,
    ) -> Result<Option<DriveConnectionWrite>, CallStoreError>;
}

#[async_trait::async_trait]
impl MediaStore for PostgresStore {
    async fn call_media(&self, id: CallId) -> Result<Option<CallMediaRecord>, CallStoreError> {
        self.0.call_media(id).await.map_err(CallStoreError::from)
    }

    async fn mark_media_purge_due(
        &self,
        retention: MediaRetention,
    ) -> Result<PurgeSweep, CallStoreError> {
        self.0
            .mark_media_purge_due(retention)
            .await
            .map_err(CallStoreError::from)
    }

    async fn media_purge_due(&self) -> Result<Vec<CallMediaRecord>, CallStoreError> {
        self.0.media_purge_due().await.map_err(CallStoreError::from)
    }

    async fn media_purge_kept(&self) -> Result<Vec<CallMediaRecord>, CallStoreError> {
        self.0
            .media_purge_kept()
            .await
            .map_err(CallStoreError::from)
    }

    async fn media_erase_due(&self) -> Result<Vec<CallMediaRecord>, CallStoreError> {
        self.0.media_erase_due().await.map_err(CallStoreError::from)
    }

    async fn desktop_voice_erases(&self) -> Result<Vec<DesktopVoiceErase>, CallStoreError> {
        lifefs_store::voice_redaction::desktop_voice_erases(&self.0)
            .await
            .map_err(CallStoreError::from)
    }

    async fn old_call_log_erases(&self) -> Result<Vec<OldCallLogErase>, CallStoreError> {
        self.0
            .old_call_log_erases()
            .await
            .map_err(CallStoreError::from)
    }

    async fn confirm_old_call_log_erased(
        &self,
        meeting: MeetingId,
    ) -> Result<OldCallLogReport, CallStoreError> {
        self.0
            .confirm_old_call_log_erased(meeting)
            .await
            .map_err(CallStoreError::from)
    }

    async fn stray_stems_erases(&self) -> Result<Vec<StrayStemsErase>, CallStoreError> {
        self.0
            .stray_stems_erases()
            .await
            .map_err(CallStoreError::from)
    }

    async fn call_media_transitions(
        &self,
        id: CallId,
    ) -> Result<Vec<CallMediaTransition>, CallStoreError> {
        self.0
            .call_media_transitions(id)
            .await
            .map_err(CallStoreError::from)
    }

    async fn replay_media_lines(&self) -> Result<MediaReplay, CallStoreError> {
        self.0
            .replay_media_lines()
            .await
            .map_err(CallStoreError::from)
    }

    async fn drive_connection(&self) -> Result<Option<DriveConnection>, CallStoreError> {
        self.0
            .drive_connection()
            .await
            .map_err(CallStoreError::from)
    }

    async fn apply_drive_event(
        &self,
        account: Option<&str>,
        event: &SourceConnectionEvent,
    ) -> Result<Option<DriveConnectionWrite>, CallStoreError> {
        self.0
            .apply_drive_event(account, event)
            .await
            .map_err(CallStoreError::from)
    }
}

/// Logs what a stored call-audio line did to its call's media record. No field holds a file
/// name or a call key.
pub fn log_line_change(change: MediaLineChange) {
    // One tracing call per function: each macro expansion counts toward the cognitive
    // complexity lint.
    match change {
        MediaLineChange::NotDue => {}
        MediaLineChange::Moved(state) => log_moved(state),
        MediaLineChange::DeleteReported => log_delete_reported(),
        MediaLineChange::NoCall => log_no_call(),
        MediaLineChange::NoRecord => log_no_record(),
        MediaLineChange::Refused(refusal) => log_refused(refusal),
        MediaLineChange::BadDriveFolderId => log_bad_drive_folder_id(),
        MediaLineChange::DeleteNotDue(state) => log_delete_not_due(state),
        MediaLineChange::KeptReported(reason) => log_kept_reported(reason),
        MediaLineChange::EraseReported => log_erase_reported(),
    }
}

/// A call that is too recent by the Mac's clock is kept on every pass until it is old enough,
/// so that report is routine. Every other reason needs the owner.
fn log_kept_reported(reason: PurgeKept) {
    match reason {
        PurgeKept::TooRecent => log_kept_too_recent(),
        PurgeKept::NoArchiveFolder
        | PurgeKept::DuplicatePath
        | PurgeKept::NoMedia
        | PurgeKept::NoMatchingFolder
        | PurgeKept::ArchiveNotVerified
        | PurgeKept::JobOpen
        | PurgeKept::DeleteFailed
        | PurgeKept::ArchiveOff
        | PurgeKept::DriveNeedsConsent
        | PurgeKept::OtherDriveFolder
        | PurgeKept::LocalFault => log_kept_for_owner(reason),
    }
}

fn log_kept_too_recent() {
    tracing::info!(
        media.purge_kept = <&'static str>::from(PurgeKept::TooRecent),
        "the desktop kept a call's local media files: the call is too recent on this Mac"
    );
}

fn log_kept_for_owner(reason: PurgeKept) {
    tracing::warn!(
        error.kind = "call_media_purge_kept",
        media.purge_kept = <&'static str>::from(reason),
        "the desktop kept a call's local media files that are due for purge"
    );
}

fn log_delete_reported() {
    tracing::info!(
        lifecycle.name = "call_media",
        lifecycle.to = <&'static str>::from(CallMedia::Purged),
        "the desktop reported that it deleted a call's local media files"
    );
}

fn log_erase_reported() {
    tracing::info!(
        lifecycle.name = "call_media",
        lifecycle.to = <&'static str>::from(CallMedia::Erased),
        "the desktop reported a purged meeting's media erased on the Mac and on Drive"
    );
}

fn log_bad_drive_folder_id() {
    tracing::warn!(
        error.kind = "call_media_bad_drive_folder_id",
        "a media_archived line names no Drive folder id, or one with characters a Drive id never holds; the line is stored and the record is unchanged"
    );
}

fn log_delete_not_due(state: CallMedia) {
    tracing::warn!(
        error.kind = "call_media_delete_not_due",
        lifecycle.name = "call_media",
        lifecycle.from = <&'static str>::from(state),
        "a media_purged or media_purge_kept line names a record not marked due for purge; the record is unchanged"
    );
}

fn log_moved(state: CallMedia) {
    tracing::info!(
        lifecycle.name = "call_media",
        lifecycle.to = <&'static str>::from(state),
        "call media record moved"
    );
}

fn log_no_call() {
    tracing::warn!(
        error.kind = "call_media_without_call",
        "a media_finalized or media_finalize_failed line has no call; the line is stored and the replay job makes the record once the call exists"
    );
}

fn log_no_record() {
    tracing::warn!(
        error.kind = "call_media_without_record",
        "a media line names a call with no media record; the line is stored, and the replay job applies an archive line later"
    );
}

fn log_refused(refusal: CallMediaError) {
    tracing::warn!(
        error.kind = "call_media_transition_refused",
        lifecycle.name = "call_media",
        lifecycle.from = <&'static str>::from(refusal.current),
        "the media record does not take the line's event; the record is unchanged"
    );
}
