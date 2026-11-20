//! One media record per call: where the call's files on the Mac are in their life, and the
//! manifest that names them. The record is derived from the `media_finalized`, `media_archived`
//! and `media_purged` call-audio observations and from the purge job, so
//! [`Store::replay_media_lines`] can rebuild it.
//!
//! Every state change goes through [`lifefs_core::call_media::step`] and is written to
//! `call_media_transitions`. The server sees no
//! `Stems` or `Finalizing` state: the desktop reports a finished finalize only, so a
//! `media_finalized` line walks `Stems -> Finalizing -> Finalized` in one write.
//!
//! The purge has two halves. The purge job moves a record `Archived -> Purged` with the
//! `PurgeDue` event: from then on Drive is the copy of record and the desktop may delete the
//! local files. The desktop then deletes them and sends `media_purged`, which sets `purged_at`;
//! the line is refused for a record the job has not marked.
//! [`LocalFiles`] names the three cases, so no reader compares a state with a null time.

mod lines;
mod replay;

use jiff::Timestamp;
use lifefs_core::call_media::{CallMediaError, step};
use lifefs_core::{CallFolderName, CallId, CallMedia, CallMediaEvent, MediaManifest};
use sqlx::postgres::PgRow;
use sqlx::{PgConnection, Row};
use time::OffsetDateTime;

pub(crate) use lines::apply_line_in;
pub use replay::MediaReplay;

use crate::{Error, Result, Store, calls, clock};

/// Whether the call's media files are on the Mac.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LocalFiles {
    /// The files are in the call folder.
    OnDisk,
    /// The server marked the record due for purge. The desktop has not reported the delete.
    DeleteDue { marked_at: Timestamp },
    /// The desktop reported that it deleted the files.
    Deleted { deleted_at: Timestamp },
}

/// The media record of one call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CallMediaRecord {
    pub call_id: CallId,
    pub call_key: String,
    /// The end of the capture's last sample: the `at` of the call's media lines.
    pub media_at: Timestamp,
    pub state: CallMedia,
    pub manifest: MediaManifest,
    /// `None` until Drive holds a verified copy.
    pub drive_folder_id: Option<String>,
    /// The call folder's name on the Mac. `None` for a record whose finalize line did not
    /// carry it.
    pub call_folder: Option<CallFolderName>,
    pub finalized_at: Timestamp,
    pub archived_at: Option<Timestamp>,
    pub local_files: LocalFiles,
}

/// What a call-audio line did to its call's media record.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaLineChange {
    /// The line is no media line, or its observation was stored before.
    NotDue,
    /// The record is now in this state.
    Moved(CallMedia),
    /// No call owns a `media_finalized` line yet. The observation is stored; no record is made.
    NoCall,
    /// A `media_archived` or `media_purged` line names a call key with no media record.
    NoRecord,
    /// The record's state does not take the line's event. The record is unchanged.
    Refused(CallMediaError),
    /// A `media_archived` line names no Drive folder. The record is unchanged.
    EmptyDriveFolder,
    /// A `media_purged` line for a record the purge job has not marked, here in this state. The
    /// record is unchanged; the replay applies the line once the record is marked.
    DeleteNotDue(CallMedia),
    /// A `media_purged` line recorded that the desktop deleted the files.
    DeleteReported,
}

/// What one purge sweep marked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PurgeSweep {
    pub marked: Vec<CallId>,
    /// Due records whose `PurgeDue` step was refused. They stay as they are, with their files.
    pub refused: Vec<CallId>,
}

/// Writes one state change of `call`'s record to `call_media_transitions`.
pub(crate) async fn record_transition(
    connection: &mut PgConnection,
    call: CallId,
    from: CallMedia,
    event: CallMediaEvent,
    to: CallMedia,
) -> Result<()> {
    sqlx::query(
        "INSERT INTO call_media_transitions (call_id, from_state, to_state, event)
         VALUES ($1, $2, $3, $4)",
    )
    .bind(call.as_uuid())
    .bind(<&'static str>::from(from))
    .bind(<&'static str>::from(to))
    .bind(<&'static str>::from(event))
    .execute(connection)
    .await?;
    Ok(())
}

fn optional_time(at: Option<OffsetDateTime>, field: &'static str) -> Result<Option<Timestamp>> {
    at.map(|at| clock::from_db(at, field)).transpose()
}

fn read_record(row: &PgRow) -> Result<CallMediaRecord> {
    let state = row.try_get::<String, _>("state")?.parse::<CallMedia>()?;
    let marked_at = optional_time(row.try_get("purge_marked_at")?, "purge_marked_at")?;
    let purged_at = optional_time(row.try_get("purged_at")?, "purged_at")?;
    let local_files = match (state, marked_at, purged_at) {
        (CallMedia::Purged, _, Some(deleted_at)) => LocalFiles::Deleted { deleted_at },
        (CallMedia::Purged, Some(marked_at), None) => LocalFiles::DeleteDue { marked_at },
        (CallMedia::Purged, None, None) => {
            return Err(Error::Corrupt {
                field: "call_media.purge_marked_at",
            });
        }
        (
            CallMedia::Stems
            | CallMedia::Finalizing
            | CallMedia::Finalized
            | CallMedia::Archived
            | CallMedia::FinalizeFailed,
            _,
            _,
        ) => LocalFiles::OnDisk,
    };
    Ok(CallMediaRecord {
        call_id: CallId::from_uuid(row.try_get("call_id")?),
        call_key: row.try_get("call_key")?,
        media_at: clock::from_db(row.try_get("media_at")?, "media_at")?,
        state,
        manifest: serde_json::from_value(row.try_get("manifest")?)?,
        drive_folder_id: row.try_get("drive_folder_id")?,
        call_folder: row
            .try_get::<Option<String>, _>("call_folder")?
            .map(|name| CallFolderName::parse(&name))
            .transpose()
            .map_err(|_| Error::Corrupt {
                field: "call_media.call_folder",
            })?,
        finalized_at: clock::from_db(row.try_get("finalized_at")?, "finalized_at")?,
        archived_at: optional_time(row.try_get("archived_at")?, "archived_at")?,
        local_files,
    })
}

impl Store {
    /// The call's media record. `None` when the desktop reported no finalized media for it.
    ///
    /// # Errors
    /// [`Error::CallNotFound`], [`Error::StoredVariant`] or [`Error::Database`].
    pub async fn call_media(&self, call: CallId) -> Result<Option<CallMediaRecord>> {
        let is_known: bool =
            sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM calls WHERE id = $1)")
                .bind(call.as_uuid())
                .fetch_one(&self.pool)
                .await?;
        if !is_known {
            return Err(Error::CallNotFound(call));
        }
        let row = sqlx::query(
            "SELECT call_id, call_key, media_at, state, manifest, drive_folder_id, call_folder,
                    finalized_at, archived_at, purge_marked_at, purged_at
             FROM call_media WHERE call_id = $1",
        )
        .bind(call.as_uuid())
        .fetch_optional(&self.pool)
        .await?;
        row.as_ref().map(read_record).transpose()
    }

    /// Moves every record that is `Archived` and whose call's capture ended at least
    /// `retention_days` ago to `Purged`, through `step` with `PurgeDue`. A record in any other
    /// state is not read, and `step` would refuse it.
    ///
    /// # Errors
    /// [`Error::Invalid`] for zero days, [`Error::StoredVariant`] or [`Error::Database`].
    pub async fn mark_media_purge_due(&self, retention_days: u32) -> Result<PurgeSweep> {
        if retention_days == 0 {
            return Err(Error::Invalid {
                field: "retention_days",
                reason: "must be at least 1",
            });
        }
        let mut transaction = self.pool.begin().await?;
        calls::lock(&mut transaction).await?;
        let rows = sqlx::query(
            "SELECT call_id, state FROM call_media
             WHERE state = $1 AND media_at <= now() - make_interval(days => $2)
             FOR UPDATE",
        )
        .bind(<&'static str>::from(CallMedia::Archived))
        .bind(i32::try_from(retention_days).map_err(|_| Error::Invalid {
            field: "retention_days",
            reason: "is too large",
        })?)
        .fetch_all(&mut *transaction)
        .await?;
        let (mut marked, mut refused) = (Vec::new(), Vec::new());
        for row in &rows {
            let call = CallId::from_uuid(row.try_get("call_id")?);
            let current = row.try_get::<String, _>("state")?.parse::<CallMedia>()?;
            // A refusal leaves the record as it is: the files stay.
            let Ok(next) = step(&current, &CallMediaEvent::PurgeDue) else {
                refused.push(call);
                continue;
            };
            sqlx::query(
                "UPDATE call_media SET state = $2, purge_marked_at = now() WHERE call_id = $1",
            )
            .bind(call.as_uuid())
            .bind(<&'static str>::from(next))
            .execute(&mut *transaction)
            .await?;
            record_transition(
                &mut transaction,
                call,
                current,
                CallMediaEvent::PurgeDue,
                next,
            )
            .await?;
            marked.push(call);
        }
        transaction.commit().await?;
        Ok(PurgeSweep { marked, refused })
    }

    /// The records marked due for purge whose delete the desktop has not reported, oldest
    /// capture first.
    ///
    /// # Errors
    /// [`Error::StoredVariant`] or [`Error::Database`].
    pub async fn media_purge_due(&self) -> Result<Vec<CallMediaRecord>> {
        let rows = sqlx::query(
            "SELECT call_id, call_key, media_at, state, manifest, drive_folder_id, call_folder,
                    finalized_at, archived_at, purge_marked_at, purged_at
             FROM call_media WHERE state = $1 AND purged_at IS NULL ORDER BY media_at",
        )
        .bind(<&'static str>::from(CallMedia::Purged))
        .fetch_all(&self.pool)
        .await?;
        rows.iter().map(read_record).collect()
    }
}
