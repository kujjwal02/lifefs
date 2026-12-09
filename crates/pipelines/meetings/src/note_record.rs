//! What a render leaves behind: the note file written from its plan, and the `note_writes` row
//! for a write, a kept note or a refusal (decision 141).

use lifefs_core::{
    FailureCause, FailureKind, InputRevision, MeetingId, PipelineVersion, StepFailure,
};
use lifefs_projector::{NotePlan, OwnershipUpdate, ProjectorError, WriteOutcome};
use lifefs_store::{
    NewNoteWrite, NoteHashes, NoteStatus, NoteWriteOutcome, RefusedNoteWrite, Store,
};

use crate::LeaseCheck;
use crate::fault::StepFault;
use crate::render::projector_fault;

/// The note a write goes to, and the facts its record keeps.
pub(crate) struct WriteTarget<'run> {
    pub(crate) store: &'run Store,
    pub(crate) pipeline_version: &'run PipelineVersion,
    pub(crate) meeting: MeetingId,
    pub(crate) revision: InputRevision,
    pub(crate) status: NoteStatus,
}

/// What the render left on disk, and the render to record as the note's revision.
pub(crate) struct WrittenNote {
    pub(crate) outcome: NoteWriteOutcome,
    pub(crate) bytes_written: u64,
    pub(crate) rendered_markdown: String,
}

/// Records a render that wrote nothing, so the note state reads the revision as written.
pub(crate) async fn record_kept(
    target: &WriteTarget<'_>,
    note_path: &std::path::Path,
    rendered_markdown: String,
) -> Result<WrittenNote, StepFault> {
    target
        .store
        .record_note_write(&NewNoteWrite {
            meeting: target.meeting,
            input_revision: target.revision,
            note_path: path_text(note_path)?,
            hashes: NoteHashes::Kept,
            status: target.status,
            outcome: NoteWriteOutcome::Unchanged,
            bytes_written: 0,
            pipeline_version: target.pipeline_version.clone(),
        })
        .await
        .map_err(|error| StepFault::store(&error))?;
    Ok(WrittenNote {
        outcome: NoteWriteOutcome::Unchanged,
        bytes_written: 0,
        rendered_markdown,
    })
}

/// Records a render the owner's edits refused and returns its `NeedsUser` fault. The lease is
/// confirmed first: a worker that lost its job must not mark a note the new holder may write.
pub(crate) async fn record_refusal<L: LeaseCheck>(
    target: &WriteTarget<'_>,
    refusal: &ProjectorError,
    lease: &L,
) -> StepFault {
    if let Err(lost) = lease.confirm().await {
        return StepFault {
            failure: StepFailure::Transient,
            cause: FailureCause::Fault,
            error_text: lost.to_string(),
        };
    }
    let recorded = target
        .store
        .record_note_refused_for_edits(&RefusedNoteWrite {
            meeting: target.meeting,
            input_revision: target.revision,
            status: target.status,
            pipeline_version: target.pipeline_version.clone(),
        })
        .await;
    match recorded {
        Ok(()) => projector_fault(refusal),
        Err(error) => StepFault::store(&error),
    }
}

/// Stores the pending hash, confirms the lease, writes the plan and records the write.
pub(crate) async fn write_planned<L: LeaseCheck>(
    target: &WriteTarget<'_>,
    plan: NotePlan,
    lease: &L,
) -> Result<WrittenNote, StepFault> {
    let store = target.store;
    let rendered_markdown = plan.uncorrected_contents().to_owned();
    let note_path = path_text(plan.note_path())?;
    if let Some(note_sha256) = plan.pending_note_sha256() {
        store
            .add_pending_note_sha256(target.meeting, &note_path, note_sha256)
            .await
            .map_err(|error| StepFault::store(&error))?;
    }
    lease.confirm().await.map_err(|lost| StepFault {
        failure: StepFailure::Transient,
        cause: FailureCause::Fault,
        error_text: lost.to_string(),
    })?;
    let on_disk = commit(plan)?;
    store
        .record_note_write(&NewNoteWrite {
            meeting: target.meeting,
            input_revision: target.revision,
            note_path,
            hashes: on_disk.hashes,
            status: target.status,
            outcome: on_disk.outcome,
            bytes_written: on_disk.bytes_written,
            pipeline_version: target.pipeline_version.clone(),
        })
        .await
        .map_err(|error| StepFault::store(&error))?;
    Ok(WrittenNote {
        outcome: on_disk.outcome,
        bytes_written: on_disk.bytes_written,
        rendered_markdown,
    })
}

struct NoteOnDisk {
    outcome: NoteWriteOutcome,
    bytes_written: u64,
    hashes: NoteHashes,
}

/// Writes the planned note and returns what to record.
fn commit(plan: NotePlan) -> Result<NoteOnDisk, StepFault> {
    let projection = plan.commit().map_err(|error| projector_fault(&error))?;
    let outcome = match projection.outcome {
        WriteOutcome::Created => NoteWriteOutcome::Created,
        WriteOutcome::Updated => NoteWriteOutcome::Updated,
        WriteOutcome::Unchanged => NoteWriteOutcome::Unchanged,
    };
    let bytes_written = match outcome {
        NoteWriteOutcome::Unchanged => 0,
        NoteWriteOutcome::Created | NoteWriteOutcome::Updated => {
            std::fs::metadata(&projection.note_path)
                .map_err(|error| {
                    StepFault::of_kind(
                        FailureKind::Transient,
                        format!("reading the written note's size: {error}"),
                    )
                })?
                .len()
        }
    };
    let hashes = match projection.ownership_update {
        OwnershipUpdate::WholeNote {
            note_sha256,
            section_sha256s,
        } => NoteHashes::WholeNote {
            note_sha256,
            section_sha256s,
        },
        OwnershipUpdate::OneSection {
            name,
            section_sha256,
        } => NoteHashes::OneSection {
            name: name.to_owned(),
            section_sha256,
        },
    };
    Ok(NoteOnDisk {
        outcome,
        bytes_written,
        hashes,
    })
}

pub(crate) fn path_text(path: &std::path::Path) -> Result<String, StepFault> {
    path.to_str()
        .map(str::to_owned)
        .ok_or_else(|| StepFault::needs_user("the note path is not valid UTF-8".to_owned()))
}
