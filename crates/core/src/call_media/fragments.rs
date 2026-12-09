//! What the desktop reports about a finalized call's video fragments (decision 128). The
//! fragment release lifecycle itself lives in the call folder, in `call-finalize`; the server
//! keeps only the last report, so the meeting page and the Settings list of kept calls show a
//! release that kept the fragments, as they show a refused purge (decision 79).

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use strum::{Display, EnumString, IntoStaticStr, VariantArray};

use crate::{ClosedSet, UnknownVariant};

/// Why a release pass kept every video fragment of a finalized call folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[derive(JsonSchema, EnumString, IntoStaticStr, Display, VariantArray)]
#[strum(serialize_all = "snake_case")]
#[strum(parse_err_ty = UnknownVariant, parse_err_fn = UnknownVariant::of::<Self>)]
pub enum FragmentsKept {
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
    /// A placed video part ends after the length finalize recorded for `call.mp4`. Stored
    /// reports and records may hold it; no pass gives it, since a part the mux wrote short keeps
    /// its segment folder as unplaced.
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

impl ClosedSet for FragmentsKept {
    const FIELD: &'static str = "fragments_kept";
}

/// Where a call folder's fragment release stands after one pass.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "release", rename_all = "snake_case")]
pub enum FragmentsReport {
    /// The pass kept every fragment for `reason`. A later pass tries again.
    Kept { reason: FragmentsKept },
    /// The last allowed pass kept every fragment for `reason`. No pass tries again; the
    /// fragments stay until the media purge (decision 123).
    GaveUp { reason: FragmentsKept },
    /// The pass deleted the fragments `call.mp4` holds.
    Released,
}
