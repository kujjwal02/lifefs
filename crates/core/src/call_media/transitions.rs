//! The transition table of [`CallMedia`] and [`step`], the only way a state changes.

use super::{CallMedia, CallMediaError, CallMediaEvent, CallMediaRejection};

/// One legal move: in state `from`, event `event` leads to state `to`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct CallMediaTransitionRule {
    from: CallMedia,
    event: CallMediaEvent,
    to: CallMedia,
}

const fn rule(from: CallMedia, event: CallMediaEvent, to: CallMedia) -> CallMediaTransitionRule {
    CallMediaTransitionRule { from, event, to }
}

/// Every legal move. [`step`] rejects a move missing from this table. `Purged` is a target only
/// from `PurgeDue` and `PurgeKept`, which only `Archived` reaches, so no path deletes media that
/// Drive has not verified, but for the video alone: `VideoPurged` follows `VideoPurgeDue` or
/// `VideoPurgeKept`, which only the owner's switch of decision 112 marks, or the
/// `VideoPurgeWithdrawn` that switching it off leaves while a pass may still hold the mark. The
/// stems stay. A Drive copy verified while a video purge is due ends that mark, so the purge of
/// every file takes over. `EraseDue` and `Erased` take no event but the erase's own, so nothing
/// brings back the media of a purged meeting.
const CALL_MEDIA_TRANSITIONS: &[CallMediaTransitionRule] = {
    use CallMedia as S;
    use CallMediaEvent as E;
    &[
        rule(S::Stems, E::FinalizeStarted, S::Finalizing),
        // Decision 64: a host killed during the mux leaves a stored `Finalizing`, and the resumed
        // job starts the finalize again.
        rule(S::Finalizing, E::FinalizeStarted, S::Finalizing),
        rule(S::Finalizing, E::FinalizeSucceeded, S::Finalized),
        rule(S::Finalizing, E::FinalizeFailed, S::FinalizeFailed),
        // A failed finalize job can be queued again.
        rule(S::FinalizeFailed, E::FinalizeStarted, S::Finalizing),
        rule(S::Finalized, E::ArchiveVerified, S::Archived),
        rule(S::Archived, E::Restored, S::Archived),
        rule(S::Archived, E::PurgeDue, S::PurgeDue),
        rule(S::PurgeDue, E::PurgeKept, S::PurgeKept),
        // A later pass keeps the files for another reason.
        rule(S::PurgeKept, E::PurgeKept, S::PurgeKept),
        rule(S::PurgeDue, E::LocalFilesDeleted, S::Purged),
        rule(S::PurgeKept, E::LocalFilesDeleted, S::Purged),
        // A restore puts the files back on disk next to the Drive copy, and the retention
        // counts again.
        rule(S::PurgeDue, E::Restored, S::Archived),
        rule(S::PurgeKept, E::Restored, S::Archived),
        rule(S::Purged, E::Restored, S::Archived),
        // Decision 112: the video purge with no Drive copy. The desktop reports it with the same
        // keep and delete lines as the purge of every file.
        rule(S::Finalized, E::VideoPurgeDue, S::VideoPurgeDue),
        rule(S::VideoPurgeDue, E::PurgeKept, S::VideoPurgeKept),
        rule(S::VideoPurgeKept, E::PurgeKept, S::VideoPurgeKept),
        rule(S::VideoPurgeDue, E::LocalFilesDeleted, S::VideoPurged),
        rule(S::VideoPurgeKept, E::LocalFilesDeleted, S::VideoPurged),
        // The switch went off before the delete.
        rule(
            S::VideoPurgeDue,
            E::VideoPurgeWithdrawn,
            S::VideoPurgeWithdrawn,
        ),
        rule(
            S::VideoPurgeKept,
            E::VideoPurgeWithdrawn,
            S::VideoPurgeWithdrawn,
        ),
        // The switch went off while the desktop deleted the video of a mark it held. The delete
        // happened, so the record takes it.
        rule(S::VideoPurgeWithdrawn, E::LocalFilesDeleted, S::VideoPurged),
        // The switch came back on before any late delete.
        rule(S::VideoPurgeWithdrawn, E::VideoPurgeDue, S::VideoPurgeDue),
        // The owner turned the Drive copy on and the copy landed before the video purge ran.
        rule(S::VideoPurgeDue, E::ArchiveVerified, S::Archived),
        rule(S::VideoPurgeKept, E::ArchiveVerified, S::Archived),
        rule(S::VideoPurgeWithdrawn, E::ArchiveVerified, S::Archived),
        // The server stores no `Stems` or `Finalizing` record today; these rules keep an erase
        // possible for any record that is not yet archived, should one be stored.
        rule(S::Stems, E::EraseRequested, S::EraseDue),
        rule(S::Finalizing, E::EraseRequested, S::EraseDue),
        rule(S::Finalized, E::EraseRequested, S::EraseDue),
        rule(S::FinalizeFailed, E::EraseRequested, S::EraseDue),
        rule(S::Archived, E::EraseRequested, S::EraseDue),
        rule(S::PurgeDue, E::EraseRequested, S::EraseDue),
        rule(S::PurgeKept, E::EraseRequested, S::EraseDue),
        rule(S::Purged, E::EraseRequested, S::EraseDue),
        rule(S::VideoPurgeDue, E::EraseRequested, S::EraseDue),
        rule(S::VideoPurgeKept, E::EraseRequested, S::EraseDue),
        rule(S::VideoPurged, E::EraseRequested, S::EraseDue),
        rule(S::VideoPurgeWithdrawn, E::EraseRequested, S::EraseDue),
        rule(S::EraseDue, E::Erased, S::Erased),
    ]
};

/// # Errors
/// Returns [`CallMediaError`] when `current` does not accept `event`, with the reason.
pub fn step(current: &CallMedia, event: &CallMediaEvent) -> Result<CallMedia, CallMediaError> {
    let refuse = |reason| CallMediaError {
        current: *current,
        event: *event,
        reason,
    };
    let next = propose(*current, *event).map_err(refuse)?;
    let is_legal = CALL_MEDIA_TRANSITIONS
        .iter()
        .any(|candidate| *candidate == rule(*current, *event, next));
    if !is_legal {
        return Err(refuse(CallMediaRejection::NotInTable));
    }
    Ok(next)
}

/// The desktop's report on a record due for a purge.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PurgeReport {
    Kept,
    Deleted,
}

fn propose(current: CallMedia, event: CallMediaEvent) -> Result<CallMedia, CallMediaRejection> {
    use CallMedia as S;
    use CallMediaEvent as E;
    match event {
        E::FinalizeStarted => finalize_started(current),
        E::FinalizeSucceeded => finalize_ended(current, S::Finalized),
        E::FinalizeFailed => finalize_ended(current, S::FinalizeFailed),
        E::ArchiveVerified => archive_verified(current),
        E::Restored => restored(current),
        E::PurgeDue => purge_due(current),
        E::PurgeKept => purge_reported(current, PurgeReport::Kept),
        E::LocalFilesDeleted => purge_reported(current, PurgeReport::Deleted),
        E::VideoPurgeDue => video_purge_due(current),
        E::VideoPurgeWithdrawn => video_purge_withdrawn(current),
        E::EraseRequested => erase_requested(current),
        E::Erased => erased(current),
    }
}

/// Every state but the erase's own takes the request: a purged meeting's media goes whatever
/// its life had reached.
const fn erase_requested(current: CallMedia) -> Result<CallMedia, CallMediaRejection> {
    match current {
        CallMedia::Stems
        | CallMedia::Finalizing
        | CallMedia::Finalized
        | CallMedia::FinalizeFailed
        | CallMedia::Archived
        | CallMedia::PurgeDue
        | CallMedia::PurgeKept
        | CallMedia::Purged
        | CallMedia::VideoPurgeDue
        | CallMedia::VideoPurgeKept
        | CallMedia::VideoPurged
        | CallMedia::VideoPurgeWithdrawn => Ok(CallMedia::EraseDue),
        CallMedia::EraseDue => Err(CallMediaRejection::Erasing),
        CallMedia::Erased => Err(CallMediaRejection::AlreadyErased),
    }
}

const fn erased(current: CallMedia) -> Result<CallMedia, CallMediaRejection> {
    match current {
        CallMedia::EraseDue => Ok(CallMedia::Erased),
        CallMedia::Erased => Err(CallMediaRejection::AlreadyErased),
        CallMedia::Stems
        | CallMedia::Finalizing
        | CallMedia::Finalized
        | CallMedia::FinalizeFailed
        | CallMedia::Archived
        | CallMedia::PurgeDue
        | CallMedia::PurgeKept
        | CallMedia::Purged
        | CallMedia::VideoPurgeDue
        | CallMedia::VideoPurgeKept
        | CallMedia::VideoPurged
        | CallMedia::VideoPurgeWithdrawn => Err(CallMediaRejection::EraseNotRequested),
    }
}

const fn finalize_started(current: CallMedia) -> Result<CallMedia, CallMediaRejection> {
    match current {
        CallMedia::Stems | CallMedia::Finalizing | CallMedia::FinalizeFailed => {
            Ok(CallMedia::Finalizing)
        }
        CallMedia::Finalized
        | CallMedia::Archived
        | CallMedia::PurgeDue
        | CallMedia::PurgeKept
        | CallMedia::Purged
        | CallMedia::VideoPurgeDue
        | CallMedia::VideoPurgeKept
        | CallMedia::VideoPurged
        | CallMedia::VideoPurgeWithdrawn => Err(CallMediaRejection::AlreadyFinalized),
        CallMedia::EraseDue => Err(CallMediaRejection::Erasing),
        CallMedia::Erased => Err(CallMediaRejection::AlreadyErased),
    }
}

/// A running finalize ended in `outcome`.
const fn finalize_ended(
    current: CallMedia,
    outcome: CallMedia,
) -> Result<CallMedia, CallMediaRejection> {
    match current {
        CallMedia::Finalizing => Ok(outcome),
        CallMedia::Stems | CallMedia::FinalizeFailed => Err(CallMediaRejection::NotFinalizing),
        CallMedia::Finalized
        | CallMedia::Archived
        | CallMedia::PurgeDue
        | CallMedia::PurgeKept
        | CallMedia::Purged
        | CallMedia::VideoPurgeDue
        | CallMedia::VideoPurgeKept
        | CallMedia::VideoPurged
        | CallMedia::VideoPurgeWithdrawn => Err(CallMediaRejection::AlreadyFinalized),
        CallMedia::EraseDue => Err(CallMediaRejection::Erasing),
        CallMedia::Erased => Err(CallMediaRejection::AlreadyErased),
    }
}

/// A video purge mark falls away with the copy: the purge of every file takes over.
const fn archive_verified(current: CallMedia) -> Result<CallMedia, CallMediaRejection> {
    match current {
        CallMedia::Finalized
        | CallMedia::VideoPurgeDue
        | CallMedia::VideoPurgeKept
        | CallMedia::VideoPurgeWithdrawn => Ok(CallMedia::Archived),
        CallMedia::Stems | CallMedia::Finalizing | CallMedia::FinalizeFailed => {
            Err(CallMediaRejection::NotFinalized)
        }
        CallMedia::Archived | CallMedia::PurgeDue | CallMedia::PurgeKept | CallMedia::Purged => {
            Err(CallMediaRejection::AlreadyArchived)
        }
        CallMedia::VideoPurged => Err(CallMediaRejection::VideoGone),
        CallMedia::EraseDue => Err(CallMediaRejection::Erasing),
        CallMedia::Erased => Err(CallMediaRejection::AlreadyErased),
    }
}

const fn restored(current: CallMedia) -> Result<CallMedia, CallMediaRejection> {
    match current {
        CallMedia::Archived | CallMedia::PurgeDue | CallMedia::PurgeKept | CallMedia::Purged => {
            Ok(CallMedia::Archived)
        }
        CallMedia::Stems
        | CallMedia::Finalizing
        | CallMedia::Finalized
        | CallMedia::FinalizeFailed
        | CallMedia::VideoPurgeDue
        | CallMedia::VideoPurgeKept
        | CallMedia::VideoPurged
        | CallMedia::VideoPurgeWithdrawn => Err(CallMediaRejection::NotArchived),
        CallMedia::EraseDue => Err(CallMediaRejection::Erasing),
        CallMedia::Erased => Err(CallMediaRejection::AlreadyErased),
    }
}

const fn purge_due(current: CallMedia) -> Result<CallMedia, CallMediaRejection> {
    match current {
        CallMedia::Archived => Ok(CallMedia::PurgeDue),
        CallMedia::PurgeDue | CallMedia::PurgeKept => Err(CallMediaRejection::AlreadyDue),
        CallMedia::Purged => Err(CallMediaRejection::AlreadyPurged),
        CallMedia::Stems
        | CallMedia::Finalizing
        | CallMedia::Finalized
        | CallMedia::FinalizeFailed
        | CallMedia::VideoPurgeDue
        | CallMedia::VideoPurgeKept
        | CallMedia::VideoPurged
        | CallMedia::VideoPurgeWithdrawn => Err(CallMediaRejection::NotArchived),
        CallMedia::EraseDue => Err(CallMediaRejection::Erasing),
        CallMedia::Erased => Err(CallMediaRejection::AlreadyErased),
    }
}

/// Decision 112: only a finalized record with no verified Drive copy is marked for the video
/// purge, also one whose earlier mark was withdrawn. One with a copy takes the purge of every
/// file.
const fn video_purge_due(current: CallMedia) -> Result<CallMedia, CallMediaRejection> {
    match current {
        CallMedia::Finalized | CallMedia::VideoPurgeWithdrawn => Ok(CallMedia::VideoPurgeDue),
        CallMedia::VideoPurgeDue | CallMedia::VideoPurgeKept => Err(CallMediaRejection::AlreadyDue),
        CallMedia::VideoPurged => Err(CallMediaRejection::AlreadyPurged),
        CallMedia::Stems | CallMedia::Finalizing | CallMedia::FinalizeFailed => {
            Err(CallMediaRejection::NotFinalized)
        }
        CallMedia::Archived | CallMedia::PurgeDue | CallMedia::PurgeKept | CallMedia::Purged => {
            Err(CallMediaRejection::AlreadyArchived)
        }
        CallMedia::EraseDue => Err(CallMediaRejection::Erasing),
        CallMedia::Erased => Err(CallMediaRejection::AlreadyErased),
    }
}

/// The owner's switch went off while a video purge was due and not yet done.
const fn video_purge_withdrawn(current: CallMedia) -> Result<CallMedia, CallMediaRejection> {
    match current {
        CallMedia::VideoPurgeDue | CallMedia::VideoPurgeKept => Ok(CallMedia::VideoPurgeWithdrawn),
        CallMedia::VideoPurged => Err(CallMediaRejection::AlreadyPurged),
        CallMedia::Stems
        | CallMedia::Finalizing
        | CallMedia::Finalized
        | CallMedia::VideoPurgeWithdrawn
        | CallMedia::FinalizeFailed
        | CallMedia::Archived
        | CallMedia::PurgeDue
        | CallMedia::PurgeKept
        | CallMedia::Purged => Err(CallMediaRejection::NotDue),
        CallMedia::EraseDue => Err(CallMediaRejection::Erasing),
        CallMedia::Erased => Err(CallMediaRejection::AlreadyErased),
    }
}

/// The desktop's report on a record due for a purge: it kept the files, or deleted them. A
/// video purge reports with the same lines, and the record's state says which purge it was. A
/// delete on a `VideoPurgeWithdrawn` record is a video purge whose mark was withdrawn while the
/// desktop deleted; a keep on one changes nothing, since no purge is due.
const fn purge_reported(
    current: CallMedia,
    report: PurgeReport,
) -> Result<CallMedia, CallMediaRejection> {
    match (current, report) {
        (CallMedia::PurgeDue | CallMedia::PurgeKept, PurgeReport::Kept) => Ok(CallMedia::PurgeKept),
        (CallMedia::PurgeDue | CallMedia::PurgeKept, PurgeReport::Deleted) => Ok(CallMedia::Purged),
        (CallMedia::VideoPurgeDue | CallMedia::VideoPurgeKept, PurgeReport::Kept) => {
            Ok(CallMedia::VideoPurgeKept)
        }
        (CallMedia::VideoPurgeDue | CallMedia::VideoPurgeKept, PurgeReport::Deleted) => {
            Ok(CallMedia::VideoPurged)
        }
        (CallMedia::Purged | CallMedia::VideoPurged, PurgeReport::Kept | PurgeReport::Deleted) => {
            Err(CallMediaRejection::AlreadyPurged)
        }
        (CallMedia::VideoPurgeWithdrawn, PurgeReport::Deleted) => Ok(CallMedia::VideoPurged),
        (CallMedia::VideoPurgeWithdrawn, PurgeReport::Kept)
        | (
            CallMedia::Stems
            | CallMedia::Finalizing
            | CallMedia::Finalized
            | CallMedia::FinalizeFailed
            | CallMedia::Archived,
            PurgeReport::Kept | PurgeReport::Deleted,
        ) => Err(CallMediaRejection::NotDue),
        (CallMedia::EraseDue, PurgeReport::Kept | PurgeReport::Deleted) => {
            Err(CallMediaRejection::Erasing)
        }
        (CallMedia::Erased, PurgeReport::Kept | PurgeReport::Deleted) => {
            Err(CallMediaRejection::AlreadyErased)
        }
    }
}
