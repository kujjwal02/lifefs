//! The one interface between the importer and the store.

use std::future::Future;

use crate::records::{KeyedRecord, SettingsRecord};

/// What writing one record did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WriteOutcome {
    /// No record had this key. It is stored now.
    Inserted,
    /// A record with this key and the same content digest exists. Nothing changed.
    Unchanged,
    /// A record with this key exists with another digest. The stored record stays; the sink
    /// keeps the offered digest for review. Never an overwrite.
    Conflict,
    /// The store kept what it holds and wrote nothing, by a rule of the store. Not a conflict:
    /// the sink claims no key for the record, so the next run decides again.
    Skipped(SkipReason),
}

/// Why the store skipped a record.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, strum::Display)]
pub enum SkipReason {
    /// The lifefs meeting the mc row joined already has a transcript at its input revision,
    /// such as one the transcribe step made from a call lifefs captured too.
    #[strum(to_string = "the meeting already has a transcript; it stays as it is")]
    MeetingHasTranscript,
    /// The owner deleted the meeting, so its content must not come back (decision 65).
    #[strum(to_string = "the owner deleted the meeting")]
    MeetingDeleted,
}

/// What a settings import did, field by field. Names only, never values: the field names come
/// from the sink's settings, which may group fields that change together, such as `llm`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SettingsMerge {
    /// Fields no lifefs command set that held their default; mc's value is stored now.
    pub filled: Vec<&'static str>,
    /// Fields whose stored value differs from mc's and stays: lifefs set it, or it holds a value
    /// other than its default that no marker explains.
    pub kept: Vec<&'static str>,
}

/// Where imported records go. The store implements it over Postgres; the live example over a
/// map. Each record carries its key and content digest.
pub trait ImportSink {
    type Error: std::error::Error + Send + Sync + 'static;

    /// Writes a batch: every record of one source file, or one kind of derived record. Returns
    /// one outcome per record, in batch order. A batch may be written in one transaction; an
    /// error means none of its outcomes are known, and a re-run repeats it safely.
    fn write_batch(
        &mut self,
        batch: &[KeyedRecord],
    ) -> impl Future<Output = Result<Vec<WriteOutcome>, Self::Error>> + Send;

    /// Merges mc's settings into the stored ones. Settings have no ledger key: the stored
    /// settings are the record, so a second run fills nothing.
    fn write_settings(
        &mut self,
        settings: &SettingsRecord,
    ) -> impl Future<Output = Result<SettingsMerge, Self::Error>> + Send;
}
