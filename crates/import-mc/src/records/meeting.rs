use jiff::Timestamp;
use lifefs_core::TranscriptionSource;
use lifefs_core::legacy::{ImportedJob, LegacyInputKind, LegacyMeetingId};
use lifefs_core::{ClosedSet, InputRevision, PipelineVersion, SourceKind, UnknownVariant};
use serde::{Serialize, Serializer};
use strum::{EnumString, IntoStaticStr, VariantArray};

use crate::digest::Sha256Digest;

/// The derived `Meeting` for one mc row, with one job per step (decision 24). The store gives it
/// a `MeetingId` on first insert and finds it again by `legacy_id`.
#[derive(Serialize)]
pub struct LegacyMeetingRecord {
    #[serde(serialize_with = "legacy_id_number")]
    pub legacy_id: LegacyMeetingId,
    pub source_kind: SourceKind,
    pub input_kind: LegacyInputKind,
    /// The call id: the log or payload stem, equal to the call folder name.
    pub stream_key: String,
    /// The input file under the mc data folder, such as `browser-calls/<stem>.jsonl`.
    pub input_file: String,
    pub title: Option<String>,
    pub started_at: Timestamp,
    pub input_revision: InputRevision,
    #[serde(serialize_with = "jobs_list")]
    pub jobs: Vec<ImportedJob>,
    pub mc_created_at: Timestamp,
    pub mc_updated_at: Timestamp,
}

/// The calendar match mc made, frozen: history is never matched again (cutover section 3).
#[derive(Serialize)]
pub struct CalendarMatchRecord {
    #[serde(serialize_with = "legacy_id_number")]
    pub legacy_id: LegacyMeetingId,
    /// External id of the mc-legacy observation that holds the event snapshot.
    pub observation_external_id: String,
    pub outcome: CalendarMatchOutcome,
}

#[derive(Serialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum CalendarMatchOutcome {
    Matched {
        account: String,
        event_id: String,
        title: Option<String>,
    },
    NoEvent,
}

/// mc's `extraction_json`, kept as written. It is not reproducible, so it is never recomputed.
#[derive(Serialize)]
pub struct ExtractionRecord {
    #[serde(serialize_with = "legacy_id_number")]
    pub legacy_id: LegacyMeetingId,
    pub provider: ExtractionProvider,
    pub pipeline_version: PipelineVersion,
    /// The six lists with line citations, as JSON text.
    pub extraction_json: String,
}

/// mc's `extraction_provider`. Every imported row used Claude Code with Sonnet.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, EnumString, IntoStaticStr, VariantArray)]
#[strum(parse_err_ty = UnknownVariant, parse_err_fn = UnknownVariant::of::<Self>)]
pub enum ExtractionProvider {
    // The name holds a slash, which no case rule produces.
    #[serde(rename = "claude-code/sonnet")]
    #[strum(serialize = "claude-code/sonnet")]
    ClaudeCodeSonnet,
}

impl ClosedSet for ExtractionProvider {
    const FIELD: &'static str = "extraction_provider";
}

/// A note mc wrote and lifefs now owns. Hashes come from mc's database, never from disk, so a
/// user edit stays an edit (cutover section 4).
#[derive(Serialize)]
pub struct ProjectionRecord {
    #[serde(serialize_with = "legacy_id_number")]
    pub legacy_id: LegacyMeetingId,
    /// Relative to the vault root, `/`-separated.
    pub note_path: String,
    pub note_sha256: Sha256Digest,
    /// Hashes of writes mc started but did not confirm.
    pub pending_note_sha256s: Vec<Sha256Digest>,
    pub sections: Vec<SectionDigest>,
    pub pipeline_version: PipelineVersion,
}

#[derive(Serialize)]
pub struct SectionDigest {
    pub section: NoteSection,
    pub sha256: Sha256Digest,
}

/// A note the user deleted. lifefs never writes it again.
#[derive(Serialize)]
pub struct TombstoneRecord {
    #[serde(serialize_with = "legacy_id_number")]
    pub legacy_id: LegacyMeetingId,
    /// Relative to the vault root, `/`-separated.
    pub note_path: String,
}

/// The transcript mc rendered into its note, as a `lifefs_core::Transcript` (decision 99). The
/// note is its only copy: no observation backs it, so it is frozen like the other mc rows.
#[derive(Serialize)]
pub struct TranscriptRecord {
    #[serde(serialize_with = "legacy_id_number")]
    pub legacy_id: LegacyMeetingId,
    pub pipeline_version: PipelineVersion,
    pub segment_count: u32,
    pub duration_ms: i64,
    /// SHA-256 of the transcript JSON text, as the transcribe step hashes it.
    pub transcript_sha256: Sha256Digest,
    /// A `lifefs_core::Transcript` as JSON.
    pub transcript: serde_json::Value,
}

/// How mc transcribed the meeting, from the same note's front matter. A record of its own, so a
/// transcript imported before lifefs read these keys keeps its ledger digest.
#[derive(Serialize)]
pub struct NoteTranscriptionRecord {
    #[serde(serialize_with = "legacy_id_number")]
    pub legacy_id: LegacyMeetingId,
    pub transcription: TranscriptionSource,
}

/// The `%% mc:begin <name> %%` sections of a meeting note.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, EnumString, IntoStaticStr, VariantArray)]
#[serde(rename_all = "kebab-case")]
#[strum(serialize_all = "kebab-case")]
#[strum(parse_err_ty = UnknownVariant, parse_err_fn = UnknownVariant::of::<Self>)]
pub enum NoteSection {
    Details,
    Summary,
    Decisions,
    ActionItems,
    OpenQuestions,
    MyCommitments,
    CaptionFixes,
    Transcript,
    Recording,
}

impl ClosedSet for NoteSection {
    const FIELD: &'static str = "note_section_sha256s section";
}

#[expect(
    clippy::trivially_copy_pass_by_ref,
    reason = "serde serialize_with passes a reference"
)]
fn legacy_id_number<S: Serializer>(id: &LegacyMeetingId, serializer: S) -> Result<S::Ok, S::Error> {
    serializer.serialize_i64(id.as_i64())
}

fn jobs_list<S: Serializer>(jobs: &[ImportedJob], serializer: S) -> Result<S::Ok, S::Error> {
    serializer.collect_seq(jobs.iter().map(|job| (job.kind, &job.progress)))
}
