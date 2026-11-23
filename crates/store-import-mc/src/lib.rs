//! `lifefs import mc` into Postgres: the [`ImportSink`] over the store. Each batch is one transaction.
//! The ledger (`import_records`) decides each record's outcome first; only records new to the
//! ledger reach their own tables, so a second run writes nothing.
//!
//! Settings and secrets go through `lifefs-settings`, which seals each secret value. The ledger
//! holds a keyed digest of a secret, never a plain hash of its value. Settings never reach the
//! ledger: the settings service merges them into the stored row field by field (decision 100).

mod calls;
mod error;
mod ledger;
mod mc_rows;
mod meetings;
mod observations;
mod settings;
mod transcripts;

use lifefs_core::ClosedSet;
use lifefs_import_mc::records::{
    CalendarMatchRecord, ExtractionRecord, ImportRecord, KeyedRecord, LegacyMeetingRecord,
    MediaIndexRecord, NoteTranscriptionRecord, ObservationRecord, ProjectionRecord, SecretRecord,
    SettingsRecord, SttCacheRecord, TombstoneRecord, TranscriptRecord,
};
use lifefs_import_mc::{ImportSink, SettingsMerge, WriteOutcome};
use lifefs_settings::{FieldImport, SettingsField, SettingsService};
use sqlx::PgConnection;

pub use error::{ImportError, ImportResult};
use ledger::LedgerEntry;
use lifefs_store::{Error, Result, Store};

/// Writes an mc backup's records into the store. Settings and secrets are written through
/// `settings`, whose key seals each secret.
pub struct McImportSink<'a> {
    store: &'a Store,
    settings: &'a SettingsService<Store>,
}

impl<'a> McImportSink<'a> {
    #[must_use]
    pub const fn new(store: &'a Store, settings: &'a SettingsService<Store>) -> Self {
        Self { store, settings }
    }

    async fn write(&self, batch: &[KeyedRecord]) -> ImportResult<Vec<WriteOutcome>> {
        let entries = batch
            .iter()
            .map(|record| self.ledger_entry(record))
            .collect::<Result<Vec<_>>>()?;
        let mut transaction = self.store.begin_import().await?;
        let mut outcomes = ledger::claim(&mut transaction, &entries).await?;
        let mut new = NewRecords::default();
        for (position, (outcome, record)) in outcomes.iter().zip(batch).enumerate() {
            if *outcome == WriteOutcome::Inserted {
                new.add(position, record.record());
            }
        }
        self.write_new(&mut transaction, &new, &mut outcomes)
            .await?;
        // A record the store skipped claims no key, so the next run decides again.
        let skipped: Vec<&LedgerEntry<'_>> = outcomes
            .iter()
            .zip(&entries)
            .filter(|(outcome, _)| matches!(outcome, WriteOutcome::Skipped(_)))
            .map(|(_, entry)| entry)
            .collect();
        ledger::release(&mut transaction, &skipped).await?;
        transaction.commit().await?;
        Ok(outcomes)
    }

    /// Writes records new to the ledger to their tables. An observation the observations table
    /// already holds with other bytes turns into a conflict in `outcomes`, and a transcript the
    /// store refuses into a skip.
    async fn write_new(
        &self,
        transaction: &mut PgConnection,
        new: &NewRecords<'_>,
        outcomes: &mut [WriteOutcome],
    ) -> ImportResult<()> {
        // Meetings first: the rows of every other mc kind find their meeting by mc row id.
        meetings::write_meetings(&mut *transaction, &new.meetings).await?;
        let records: Vec<&ObservationRecord> = new
            .observations
            .iter()
            .map(|(_, observation)| *observation)
            .collect();
        let stored = observations::insert(&mut *transaction, &records).await?;
        for ((position, _), outcome) in new.observations.iter().zip(stored) {
            if let Some(slot) = outcomes.get_mut(*position) {
                *slot = outcome;
            }
        }
        write_meeting_rows(&mut *transaction, new, outcomes).await?;
        // Through the settings service on its own connection. A no-op when the same value is
        // stored, so a batch that rolls back is safe to re-run.
        for record in &new.secrets {
            settings::write_secret(self.settings, record).await?;
        }
        Ok(())
    }

    fn ledger_entry<'r>(&self, record: &'r KeyedRecord) -> Result<LedgerEntry<'r>> {
        let digest = match record.record() {
            ImportRecord::Secret(secret) => {
                let slot = settings::secret_slot(secret)?;
                self.settings
                    .import_ledger_digest(&slot, &settings::secret_value(secret))
            }
            ImportRecord::Observation(_)
            | ImportRecord::LegacyMeeting(_)
            | ImportRecord::CalendarMatch(_)
            | ImportRecord::Extraction(_)
            | ImportRecord::Transcript(_)
            | ImportRecord::NoteTranscription(_)
            | ImportRecord::SttCacheEntry(_)
            | ImportRecord::MediaIndex(_)
            | ImportRecord::Projection(_)
            | ImportRecord::Tombstone(_) => *record.content_sha256().as_bytes(),
        };
        Ok(LedgerEntry {
            namespace: record.key().namespace,
            record_id: &record.key().id,
            record_kind: record.kind().as_str(),
            digest,
        })
    }
}

impl ImportSink for McImportSink<'_> {
    type Error = ImportError;

    async fn write_batch(&mut self, batch: &[KeyedRecord]) -> ImportResult<Vec<WriteOutcome>> {
        self.write(batch).await
    }

    async fn write_settings(&mut self, record: &SettingsRecord) -> ImportResult<SettingsMerge> {
        let merge = settings::write_settings(self.settings, record).await?;
        let names = |outcome| merge.fields(outcome).map(SettingsField::as_str).collect();
        Ok(SettingsMerge {
            filled: names(FieldImport::Filled),
            kept: names(FieldImport::Kept),
        })
    }
}

/// The rows that hang off an mc meeting or its call folder, one statement per kind. A
/// transcript or transcription the store refuses turns into a skip in `outcomes`.
async fn write_meeting_rows(
    transaction: &mut PgConnection,
    new: &NewRecords<'_>,
    outcomes: &mut [WriteOutcome],
) -> ImportResult<()> {
    mc_rows::write_calendar_matches(&mut *transaction, &new.calendar_matches).await?;
    mc_rows::write_extractions(&mut *transaction, &new.extractions).await?;
    let (positions, records): (Vec<usize>, Vec<_>) = new.transcripts.iter().copied().unzip();
    let written = transcripts::write_transcripts(&mut *transaction, &records).await?;
    set_outcomes(outcomes, &positions, written);
    let (positions, records): (Vec<usize>, Vec<_>) = new.transcriptions.iter().copied().unzip();
    let written = transcripts::write_transcriptions(&mut *transaction, &records).await?;
    set_outcomes(outcomes, &positions, written);
    mc_rows::write_projections(&mut *transaction, &new.projections).await?;
    mc_rows::write_tombstones(&mut *transaction, &new.tombstones).await?;
    calls::write_stt_replies(&mut *transaction, &new.stt_replies).await?;
    calls::write_media_indexes(transaction, &new.media_indexes).await?;
    Ok(())
}

/// The records of one batch that are new to the ledger, by kind. Observations keep their batch
/// position, because the observations table can still turn one into a conflict.
#[derive(Default)]
struct NewRecords<'a> {
    observations: Vec<(usize, &'a ObservationRecord)>,
    meetings: Vec<&'a LegacyMeetingRecord>,
    calendar_matches: Vec<&'a CalendarMatchRecord>,
    extractions: Vec<&'a ExtractionRecord>,
    transcripts: Vec<(usize, &'a TranscriptRecord)>,
    transcriptions: Vec<(usize, &'a NoteTranscriptionRecord)>,
    projections: Vec<&'a ProjectionRecord>,
    tombstones: Vec<&'a TombstoneRecord>,
    stt_replies: Vec<&'a SttCacheRecord>,
    media_indexes: Vec<&'a MediaIndexRecord>,
    secrets: Vec<&'a SecretRecord>,
}

impl<'a> NewRecords<'a> {
    fn add(&mut self, position: usize, record: &'a ImportRecord) {
        match record {
            ImportRecord::Observation(observation) => {
                self.observations.push((position, observation));
            }
            ImportRecord::LegacyMeeting(meeting) => self.meetings.push(meeting),
            ImportRecord::CalendarMatch(found) => self.calendar_matches.push(found),
            ImportRecord::Extraction(extraction) => self.extractions.push(extraction),
            ImportRecord::Transcript(transcript) => self.transcripts.push((position, transcript)),
            ImportRecord::NoteTranscription(transcription) => {
                self.transcriptions.push((position, transcription));
            }
            ImportRecord::Projection(projection) => self.projections.push(projection),
            ImportRecord::Tombstone(tombstone) => self.tombstones.push(tombstone),
            ImportRecord::SttCacheEntry(entry) => self.stt_replies.push(entry),
            ImportRecord::MediaIndex(index) => self.media_indexes.push(index),
            ImportRecord::Secret(secret) => self.secrets.push(secret),
        }
    }
}

fn set_outcomes(outcomes: &mut [WriteOutcome], positions: &[usize], written: Vec<WriteOutcome>) {
    for (position, outcome) in positions.iter().zip(written) {
        if let Some(slot) = outcomes.get_mut(*position) {
            *slot = outcome;
        }
    }
}

/// A count or size from mc as the `bigint` Postgres stores.
fn stored_size(size: u64, field: &'static str) -> Result<i64> {
    i64::try_from(size).map_err(|_| Error::Invalid {
        field,
        reason: "larger than a bigint",
    })
}
