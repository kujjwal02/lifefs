//! The fragments of a call whose video already left the Mac (decision 119): a purge from before
//! the purge deleted fragments left every `NNN-video` folder. `call.mp4` is gone, and the caller
//! proves a verified Drive copy of it. A segment folder goes only when `call.mp4` held every
//! frame of it, by the checks the release pass and the media purge make, read from the finalize
//! record and the media manifest. Every other segment folder stays, as the media purge keeps it
//! (decision 126): a segment recorded after the last finalize, or one the mux skipped, has no
//! verified Drive copy. When the checks cannot say what `call.mp4` held, every folder stays.
//!
//! A folder whose media purge already ran the fragment delete is no such folder: that purge
//! decided on its segment folders, and what it kept stays.
//!
//! The delete is a one-time pass in two runs. [`held_fragments`] measures what a folder holds,
//! for a dry run the owner reads. [`purge_purged_call_fragments`] deletes only when the folder
//! still holds exactly that, and records `Purged` with the folders it kept, so no release pass
//! or later run visits it again.

use std::collections::BTreeSet;
use std::path::Path;

use jiff::Timestamp;
use lifefs_core::MediaManifest;
use serde::{Deserialize, Serialize};

use super::check::segments_in_deleted_call_file;
use super::delete::Freed;
use super::purge::segment_folders;
use super::purge::{FragmentPurgeError, io_error, refuse_unsafe_entry, remove_segment_folder};
use super::release_log::{log_step, log_unplaced_unknown};
use super::{
    FragmentRelease, FragmentReleaseEvent, FragmentsKept, fragment_release, save_release, step,
};

/// The `NNN-video` folders directly in a call folder, by segment number: those the deleted
/// `call.mp4` held, which the delete removes, with the regular files they hold, and those that
/// stay.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HeldFragments {
    /// The segment folders `call.mp4` held every frame of.
    pub segments: Vec<u32>,
    pub file_count: u64,
    pub bytes: u64,
    /// The segment folders `call.mp4` did not fully hold, or every one when that cannot be told.
    pub kept_unplaced_segments: Vec<u32>,
    pub placement: CallFilePlacement,
}

/// Whether the checks told which segment folders the deleted `call.mp4` held.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "placement", rename_all = "snake_case")]
pub enum CallFilePlacement {
    /// No media manifest was given, so no segment folder counts as held.
    NotChecked,
    /// The finalize record and the media manifest say which segment folders it held.
    Told,
    /// The checks could not tell, for `reason`, so no segment folder counts as held.
    Untold { reason: FragmentsKept },
}

/// Why a planned delete did not run.
#[derive(Debug, thiserror::Error)]
pub enum PurgedCallRefusal {
    /// The folder holds other segment folders or files than the dry run measured. Nothing was
    /// deleted.
    #[error("the call folder's video fragments changed since the dry run")]
    ChangedSincePlan { now: HeldFragments },
    /// A media purge with the fragment delete took the folder; what it kept stays.
    #[error("a media purge already decided on the call folder's video fragments")]
    PurgedAlready,
    #[error(transparent)]
    Purge(#[from] FragmentPurgeError),
}

impl PurgedCallRefusal {
    /// The `error.kind` log value.
    #[must_use]
    pub const fn kind(&self) -> &'static str {
        match self {
            Self::ChangedSincePlan { .. } => "fragments.changed_since_plan",
            Self::PurgedAlready => "fragments.purged_already",
            Self::Purge(error) => error.kind(),
        }
    }
}

/// Whether a media purge already ran the fragment delete in `folder`. The fragments it left
/// are kept on purpose, so the one-time pass leaves them.
#[must_use]
pub fn is_purged_already(folder: &Path) -> bool {
    match fragment_release(folder) {
        FragmentRelease::Purged { .. } => true,
        FragmentRelease::Held
        | FragmentRelease::Kept { .. }
        | FragmentRelease::GaveUp { .. }
        | FragmentRelease::Released { .. } => false,
    }
}

/// Measures the segment folders of `folder`, split by whether its deleted `call.mp4` held them.
/// `manifest` is the folder's media manifest, whose `call.mp4` the caller proved Drive holds.
/// With no manifest, as in a folder meeting-capture purged, nothing says what `call.mp4` held,
/// and every folder stays. A segment folder to delete that holds a symlink or a folder is
/// refused, as the purge refuses it.
///
/// # Errors
///
/// `UnsafePath` for such an entry, `Io` when a folder or file cannot be read.
pub fn held_fragments(
    folder: &Path,
    manifest: Option<&MediaManifest>,
) -> Result<HeldFragments, FragmentPurgeError> {
    let (in_call_file, placement) = match manifest {
        Some(manifest) => match segments_in_deleted_call_file(folder, manifest) {
            Ok(segments) => (segments, CallFilePlacement::Told),
            Err(reason) => {
                log_unplaced_unknown(reason);
                (BTreeSet::new(), CallFilePlacement::Untold { reason })
            }
        },
        None => (BTreeSet::new(), CallFilePlacement::NotChecked),
    };
    let mut held = HeldFragments {
        segments: Vec::new(),
        file_count: 0,
        bytes: 0,
        kept_unplaced_segments: Vec::new(),
        placement,
    };
    let mut segment_folders = segment_folders(folder)?;
    segment_folders.sort_unstable_by_key(|(segment, _)| *segment);
    for (segment, segment_folder) in segment_folders {
        if !in_call_file.contains(&segment) {
            held.kept_unplaced_segments.push(segment);
            continue;
        }
        refuse_unsafe_entry(&segment_folder)?;
        for entry in std::fs::read_dir(&segment_folder).map_err(io_error(&segment_folder))? {
            let entry = entry.map_err(io_error(&segment_folder))?;
            let path = entry.path();
            held.file_count += 1;
            held.bytes += entry.metadata().map_err(io_error(&path))?.len();
        }
        held.segments.push(segment);
    }
    Ok(held)
}

/// Deletes the segment folders of `folder` that its deleted `call.mp4` held, when the folder
/// still holds exactly `planned`, and records `Purged` with the folders that stay. The caller
/// has proved that Drive holds a verified copy of `manifest`'s `call.mp4`, that `call.mp4` is
/// gone from the folder, and holds the folder and its `archive.lock`. Returns what went and
/// what stayed.
///
/// # Errors
///
/// `PurgedAlready` when a media purge took the folder, `ChangedSincePlan` when the folder holds
/// anything else now or the checks place other segments; the `FragmentPurgeError` of a delete
/// or of the record.
pub fn purge_purged_call_fragments(
    folder: &Path,
    manifest: &MediaManifest,
    planned: &HeldFragments,
    now: Timestamp,
) -> Result<HeldFragments, PurgedCallRefusal> {
    let current = fragment_release(folder);
    if let FragmentRelease::Purged { .. } = current {
        return Err(PurgedCallRefusal::PurgedAlready);
    }
    let held = held_fragments(folder, Some(manifest))?;
    if held != *planned {
        return Err(PurgedCallRefusal::ChangedSincePlan { now: held });
    }
    let mut freed = Freed::default();
    let mut first_error = None;
    for (_segment, segment_folder) in segment_folders(folder)?
        .into_iter()
        .filter(|(segment, _)| held.segments.contains(segment))
    {
        if let Err(error) = remove_segment_folder(&segment_folder, &mut freed) {
            first_error.get_or_insert(error);
        }
    }
    if let Some(error) = first_error {
        return Err(error.into());
    }
    let event = FragmentReleaseEvent::Purged {
        file_count: freed.file_count,
        bytes: freed.bytes,
        kept_unplaced_segments: held.kept_unplaced_segments.clone(),
        at: now,
    };
    if let Some(next) = step(&current, event) {
        log_step(&next);
        save_release(folder, &next).map_err(FragmentPurgeError::Record)?;
    }
    Ok(HeldFragments {
        segments: held.segments,
        file_count: freed.file_count,
        bytes: freed.bytes,
        kept_unplaced_segments: held.kept_unplaced_segments,
        placement: held.placement,
    })
}
