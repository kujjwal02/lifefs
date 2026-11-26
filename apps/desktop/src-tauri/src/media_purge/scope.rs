//! What one purge deletes. The retention purge of a call with a verified Drive copy deletes
//! every media file, stems included. The video purge of decision 112 deletes `call.mp4` alone,
//! with no Drive copy, while the owner's switch is on: the stems stay, so the call can still be
//! heard and mixed again.

use lifefs_core::{CallMedia, DriveFileId, MediaRole};

/// The desktop switch of decision 112: whether the purge may delete a call's video with no
/// Drive copy once the retention has passed. Off by default.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum VideoPurgeWithoutCopy {
    #[default]
    Off,
    #[expect(
        dead_code,
        reason = "read from the settings field `media.video_purge_without_drive_copy`, which the \
                  media handoff requests"
    )]
    On,
}

/// Which files a purge of a record deletes, by the state the server marked it with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PurgeScope {
    /// Every media file; Drive holds a verified copy.
    AllMedia,
    /// `call.mp4` when it holds video; the stems stay. The server marks it with the video
    /// purge states of decision 112.
    VideoOnly,
}

/// What every record check passed for, with what the delete needs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Approved {
    /// The archive check compares this Drive folder with the folder's receipt.
    AllMedia {
        drive_folder_id: DriveFileId,
    },
    VideoOnly,
}

impl Approved {
    pub(super) const fn scope(&self) -> PurgeScope {
        match self {
            Self::AllMedia { .. } => PurgeScope::AllMedia,
            Self::VideoOnly => PurgeScope::VideoOnly,
        }
    }
}

impl PurgeScope {
    /// The scope of a record the server marked for a purge, `None` for any other state.
    pub(super) const fn of(state: CallMedia) -> Option<Self> {
        match state {
            CallMedia::PurgeDue | CallMedia::PurgeKept => Some(Self::AllMedia),
            CallMedia::Stems
            | CallMedia::Finalizing
            | CallMedia::Finalized
            | CallMedia::Archived
            | CallMedia::Purged
            | CallMedia::FinalizeFailed
            | CallMedia::EraseDue
            | CallMedia::Erased => None,
        }
    }

    /// Whether this scope deletes a file of `role`. The finalize record stays as the folder's
    /// proof of which call it held, and the two manifests stay: they hold names and times only.
    /// A video purge deletes the video alone; a `call.mp4` of mixed audio has no video to drop.
    pub(super) const fn deletes(self, role: MediaRole) -> bool {
        match (self, role) {
            (
                Self::AllMedia,
                MediaRole::CallVideo
                | MediaRole::MixedAudio
                | MediaRole::LocalStem
                | MediaRole::RemoteStem
                | MediaRole::VideoFragment,
            )
            | (Self::VideoOnly, MediaRole::CallVideo | MediaRole::VideoFragment) => true,
            (
                Self::AllMedia,
                MediaRole::FinalizeRecord | MediaRole::AudioManifest | MediaRole::VideoManifest,
            )
            | (
                Self::VideoOnly,
                MediaRole::MixedAudio
                | MediaRole::LocalStem
                | MediaRole::RemoteStem
                | MediaRole::FinalizeRecord
                | MediaRole::AudioManifest
                | MediaRole::VideoManifest,
            ) => false,
        }
    }
}
