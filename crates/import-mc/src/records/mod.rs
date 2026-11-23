//! Everything the importer hands to an [`ImportSink`](crate::ImportSink): one closed enum of
//! records, each with a natural key and a content digest, and the settings record, which has no
//! key. A record holds content (captions, titles, settings, secrets), so none of these types
//! implements `Debug` or `Display`.

mod call;
mod meeting;
mod observation;
mod settings;

pub use call::{
    CallArchive, DriveCopy, MediaFile, MediaIndexRecord, MediaPlacement, MediaRole, StemSide,
    SttArtifact, SttCacheKey, SttCacheRecord,
};
pub use meeting::{
    CalendarMatchOutcome, CalendarMatchRecord, ExtractionProvider, ExtractionRecord,
    LegacyMeetingRecord, NoteSection, NoteTranscriptionRecord, ProjectionRecord, SectionDigest,
    TombstoneRecord, TranscriptRecord,
};
pub use observation::{ImportedSource, ObservationRecord};
pub use settings::{
    DriveConfig, LlmConfig, LlmProvider, McEffort, MeetConfig, SecretKind, SecretRecord, SecretRef,
    SecretValue, SettingsRecord, SlackConfig, TranscriptionConfig, TranscriptionProvider,
};

use lifefs_core::ClosedSet;
use serde::Serialize;
use strum::{IntoStaticStr, VariantArray};

use crate::digest::Sha256Digest;

/// A record with its idempotency key and content digest, computed once by the importer.
pub struct KeyedRecord {
    key: RecordKey,
    content_sha256: Sha256Digest,
    record: ImportRecord,
}

impl KeyedRecord {
    pub(crate) fn new(record: ImportRecord) -> Result<Self, serde_json::Error> {
        Ok(Self {
            key: record.key(),
            content_sha256: record.content_sha256()?,
            record,
        })
    }

    /// The idempotency key: a second record with this key is unchanged or a conflict.
    #[must_use]
    pub const fn key(&self) -> &RecordKey {
        &self.key
    }

    /// What a re-import compares under one key.
    #[must_use]
    pub const fn content_sha256(&self) -> Sha256Digest {
        self.content_sha256
    }

    #[must_use]
    pub const fn record(&self) -> &ImportRecord {
        &self.record
    }

    #[must_use]
    pub fn kind(&self) -> RecordKind {
        self.record.kind()
    }
}

/// One record to write. The sink matches on the variant and writes its table.
pub enum ImportRecord {
    /// Meet line, huddle line or mc-legacy calendar snapshot.
    Observation(ObservationRecord),
    LegacyMeeting(LegacyMeetingRecord),
    CalendarMatch(CalendarMatchRecord),
    Extraction(ExtractionRecord),
    Transcript(TranscriptRecord),
    NoteTranscription(NoteTranscriptionRecord),
    SttCacheEntry(SttCacheRecord),
    MediaIndex(MediaIndexRecord),
    Projection(ProjectionRecord),
    Tombstone(TombstoneRecord),
    Secret(SecretRecord),
}

/// What the import report counts. Observations split by source. The names match the
/// `record_kind` check in the `mc_import` migration.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, IntoStaticStr, VariantArray)]
#[strum(serialize_all = "kebab-case")]
pub enum RecordKind {
    MeetLine,
    HuddleLine,
    CalendarMatchObservation,
    LegacyMeeting,
    CalendarMatch,
    Extraction,
    Transcript,
    NoteTranscription,
    SttCacheEntry,
    MediaIndex,
    Projection,
    Tombstone,
    Secret,
}

impl ClosedSet for RecordKind {
    const FIELD: &'static str = "record_kind";
}

/// The idempotency key. Observations use `(source_id, external_id)`, where `source_id` is the
/// source kind name while each kind has one instance. Other records use their kind name and a
/// natural id from mc (row id, call folder, note path).
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct RecordKey {
    pub namespace: &'static str,
    pub id: String,
}

impl ImportRecord {
    #[must_use]
    pub fn kind(&self) -> RecordKind {
        match self {
            Self::Observation(observation) => observation.record_kind(),
            Self::LegacyMeeting(_) => RecordKind::LegacyMeeting,
            Self::CalendarMatch(_) => RecordKind::CalendarMatch,
            Self::Extraction(_) => RecordKind::Extraction,
            Self::Transcript(_) => RecordKind::Transcript,
            Self::NoteTranscription(_) => RecordKind::NoteTranscription,
            Self::SttCacheEntry(_) => RecordKind::SttCacheEntry,
            Self::MediaIndex(_) => RecordKind::MediaIndex,
            Self::Projection(_) => RecordKind::Projection,
            Self::Tombstone(_) => RecordKind::Tombstone,
            Self::Secret(_) => RecordKind::Secret,
        }
    }

    fn key(&self) -> RecordKey {
        let derived = |id: String| RecordKey {
            namespace: self.kind().as_str(),
            id,
        };
        match self {
            Self::Observation(observation) => RecordKey {
                namespace: observation.source_id(),
                id: observation.external_id.clone(),
            },
            Self::LegacyMeeting(meeting) => derived(meeting.legacy_id.as_i64().to_string()),
            Self::CalendarMatch(found) => derived(found.legacy_id.as_i64().to_string()),
            Self::Extraction(extraction) => derived(extraction.legacy_id.as_i64().to_string()),
            Self::Transcript(transcript) => derived(transcript.legacy_id.as_i64().to_string()),
            Self::NoteTranscription(transcription) => {
                derived(transcription.legacy_id.as_i64().to_string())
            }
            Self::SttCacheEntry(entry) => {
                derived(format!("{}/{}", entry.call_folder, entry.file_name))
            }
            Self::MediaIndex(index) => derived(index.call_folder.clone()),
            Self::Projection(projection) => derived(projection.note_path.clone()),
            Self::Tombstone(tombstone) => derived(tombstone.note_path.clone()),
            Self::Secret(secret) => derived(format!("{}/{}", secret.kind.as_str(), secret.subject)),
        }
    }

    /// Raw records hash their exact bytes; structured records hash their JSON form, whose field
    /// order is fixed by the struct.
    fn content_sha256(&self) -> Result<Sha256Digest, serde_json::Error> {
        fn json_digest(record: &impl Serialize) -> Result<Sha256Digest, serde_json::Error> {
            serde_json::to_vec(record).map(|bytes| Sha256Digest::of(&bytes))
        }
        match self {
            Self::Observation(observation) => Ok(observation.content_sha256),
            Self::SttCacheEntry(entry) => Ok(entry.content_sha256),
            Self::Secret(secret) => Ok(secret.digest()),
            Self::LegacyMeeting(meeting) => json_digest(meeting),
            Self::CalendarMatch(found) => json_digest(found),
            Self::Extraction(extraction) => json_digest(extraction),
            Self::Transcript(transcript) => json_digest(transcript),
            Self::NoteTranscription(transcription) => json_digest(transcription),
            Self::MediaIndex(index) => json_digest(index),
            Self::Projection(projection) => json_digest(projection),
            Self::Tombstone(tombstone) => json_digest(tombstone),
        }
    }
}
