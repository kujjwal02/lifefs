//! The erase list of `POST /media/purge-due` (decision 87): the copies the desktop must erase,
//! beside the records it may delete files for.

use jiff::Timestamp;
use lifefs_core::{CallFolderName, CaptureEnd, DriveFileId};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use uuid::Uuid;

use super::routes::CallMediaView;
use super::{CallMediaRecord, DesktopVoiceErase, OldCallLogErase, StrayStemsErase};

/// One copy the desktop must erase (decision 87).
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum EraseOrder {
    /// Every copy of a purged meeting's media (decision 93): the call folder on the Mac and the
    /// Drive folder. The desktop sends `media_erased` with `call_key` and `media_at` once both
    /// are gone. Listed until then.
    MeetingMedia {
        call_key: String,
        #[schema(value_type = String, format = DateTime)]
        media_at: CaptureEnd,
        /// Absent for a record whose finalize line did not carry the folder name.
        #[serde(skip_serializing_if = "Option::is_none")]
        #[schema(value_type = Option<String>)]
        call_folder: Option<CallFolderName>,
        /// Absent when the call was never archived.
        #[serde(skip_serializing_if = "Option::is_none")]
        #[schema(value_type = Option<String>)]
        drive_folder_id: Option<DriveFileId>,
    },
    /// The voice vectors of `speakers` in the `diarization` line `external_id`, which the server
    /// erased from its copy (decision 58). The desktop's copies lose them too. The erase is
    /// idempotent and needs no report, so every redaction is listed on every poll.
    Voice {
        call_key: String,
        external_id: String,
        speakers: Vec<u8>,
    },
    /// The raw call log of a purged meeting imported from the old meeting-capture app
    /// (decision 96): `input_file` is `browser-calls/<file>` or `huddles/<file>` under that app's
    /// data folder. The desktop deletes it, then sends `POST /media/old-call-logs/erased` with
    /// `meeting_id`. Listed until then.
    OldCallLog {
        meeting_id: Uuid,
        input_file: String,
    },
    /// The stems of a purged meeting's call that never finalized (decision 97). The desktop
    /// erases every call folder of `call_key` whose name gives a start from `capture_from` to
    /// `capture_to`, both included. Listed on every poll; no report comes back.
    StrayStems {
        call_key: String,
        #[schema(value_type = String, format = DateTime)]
        capture_from: Timestamp,
        #[schema(value_type = String, format = DateTime)]
        capture_to: Timestamp,
    },
}

impl From<StrayStemsErase> for EraseOrder {
    fn from(erase: StrayStemsErase) -> Self {
        Self::StrayStems {
            call_key: erase.call_key.as_str().to_owned(),
            capture_from: erase.capture_from,
            capture_to: erase.capture_to,
        }
    }
}

impl From<OldCallLogErase> for EraseOrder {
    fn from(erase: OldCallLogErase) -> Self {
        Self::OldCallLog {
            meeting_id: erase.meeting.as_uuid(),
            input_file: erase.input_file,
        }
    }
}

impl From<CallMediaRecord> for EraseOrder {
    fn from(record: CallMediaRecord) -> Self {
        Self::MeetingMedia {
            call_key: record.call_key,
            media_at: record.media_at,
            call_folder: record.call_folder,
            drive_folder_id: record.drive_folder_id,
        }
    }
}

impl From<DesktopVoiceErase> for EraseOrder {
    fn from(erase: DesktopVoiceErase) -> Self {
        Self::Voice {
            call_key: erase.call_key.as_str().to_owned(),
            external_id: erase.external_id,
            speakers: erase.speakers,
        }
    }
}

/// `POST /media/purge-due` reply.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct PurgeDueReply {
    /// The records the desktop may delete local files for, oldest first: state `purge_due` or
    /// `purge_kept`, each with a verified Drive copy. Empty while `media.purge_enabled` is off.
    pub records: Vec<CallMediaView>,
    /// The copies the desktop must erase: purged meetings' media first, then old call logs,
    /// then stray stems, then voice vectors.
    /// Sent whatever `media.purge_enabled` says: it is the owner's delete, not the retention.
    pub erase: Vec<EraseOrder>,
}
