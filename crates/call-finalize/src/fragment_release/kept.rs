//! The reasons a release pass keeps every fragment of a folder.

use serde::{Deserialize, Serialize};

/// Why a pass kept every fragment of a folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum FragmentsKept {
    /// The finalize record's last run did not write `call.mp4` from the manifests as they are
    /// now, or `call.mp4` is gone.
    NotFinalized,
    /// `call.mp4` is no regular file, or is empty.
    CallFileNotRegular,
    /// `call.mp4` differs in size from the finalize record, or in size or SHA-256 from the
    /// media manifest.
    CallFileChanged,
    /// The media manifest says `call.mp4` holds no video, yet the plan places video parts.
    NoVideoInCallFile,
    /// A placed video part ends after the length finalize recorded for `call.mp4`.
    CallFileShort,
    /// The media manifest lists fragments, as for a call imported from mc: the archive and the
    /// retention purge own them.
    FragmentsInManifest,
    /// A segment folder or a fragment is a symlink, no regular file, or outside its segment
    /// folder.
    UnsafePath,
    /// A file could not be deleted. Others may be gone; each is in `call.mp4`.
    DeleteFailed,
    /// A manifest or a file's metadata could not be read.
    LocalFault,
}

impl FragmentsKept {
    /// The reason's name, for the `media.fragments_kept` log field.
    pub(super) const fn as_str(self) -> &'static str {
        match self {
            Self::NotFinalized => "not_finalized",
            Self::CallFileNotRegular => "call_file_not_regular",
            Self::CallFileChanged => "call_file_changed",
            Self::NoVideoInCallFile => "no_video_in_call_file",
            Self::CallFileShort => "call_file_short",
            Self::FragmentsInManifest => "fragments_in_manifest",
            Self::UnsafePath => "unsafe_path",
            Self::DeleteFailed => "delete_failed",
            Self::LocalFault => "local_fault",
        }
    }
}
