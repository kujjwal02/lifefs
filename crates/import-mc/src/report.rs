//! The import report: write outcomes per record kind, found counts against a baseline, and
//! problems. It holds counts, schema names, file names and row ids only, so it is safe to print.

use std::collections::BTreeMap;

use lifefs_core::legacy::LegacyRowError;
use lifefs_core::{ClosedSet, VariantArray};
use strum::IntoStaticStr;

use crate::backup::CountsByPath;
use crate::records::RecordKind;
use crate::sink::{SettingsMerge, SkipReason, WriteOutcome};

mod display;

pub struct ImportReport {
    /// Every kind, in [`RecordKind::VARIANTS`] order, zeros included.
    pub writes: BTreeMap<RecordKind, WriteCounts>,
    /// Why the sink skipped records, per kind and reason. The count is in `writes` too.
    pub(crate) skips: BTreeMap<(RecordKind, SkipReason), u64>,
    /// Which settings fields mc filled and which lifefs kept. Every import reads the settings
    /// first.
    pub(crate) settings: SettingsMerge,
    pub baseline_source: BaselineSource,
    /// [`BaselineSource::CountsFile`]: every path in `counts.json` or in the found counts.
    /// [`BaselineSource::Selection`]: one check per record kind, expected against stored.
    pub baseline: Vec<BaselineCheck>,
    /// Every count the import found, by dotted `counts.json` path.
    pub found: BTreeMap<String, u64>,
    /// What each selected meeting's mc note gave its transcript, every outcome, zeros included.
    /// Outside `found`, because `counts.json` does not count notes.
    pub(crate) note_transcripts: BTreeMap<NoteTranscriptOutcome, u64>,
    pub problems: Vec<ImportProblem>,
    pub verdict: Verdict,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct WriteCounts {
    pub added: u64,
    pub unchanged: u64,
    pub conflict: u64,
    pub skipped: u64,
}

/// What the baseline checks compare.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BaselineSource {
    /// A full import: found counts against `counts.json`.
    CountsFile,
    /// A selection: records stored (added or unchanged) per kind against the count the
    /// `counts.json` rules give for the selected meetings. A kind with no `counts.json` rule
    /// expects every record the reader offered.
    Selection,
}

pub(crate) enum Baseline {
    CountsFile(CountsByPath),
    Selection,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BaselineCheck {
    /// Dotted `counts.json` path, such as `meet.lines_by_kind.caption`.
    pub path: String,
    /// `None`: the path is not in `counts.json`.
    pub expected: Option<u64>,
    /// `None`: the import found nothing under this path.
    pub found: Option<u64>,
}

impl BaselineCheck {
    #[must_use]
    pub fn is_match(&self) -> bool {
        self.expected == self.found
    }
}

/// `Pass` when every baseline count matches, no write conflicted and the importer skipped
/// nothing. A record the sink skipped by a store rule does not fail it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    Pass,
    Fail,
}

/// Something the importer skipped. The import goes on; the verdict fails.
#[derive(Debug)]
pub struct ImportProblem {
    /// A file under the data folder, with a line number where it applies, or `jobs row <id>`.
    pub location: String,
    pub kind: ProblemKind,
}

#[derive(Debug, thiserror::Error)]
pub enum ProblemKind {
    #[error("not JSON")]
    NotJson,
    /// `at` is the serde path of the field, never its value.
    #[error("unexpected shape at {at}")]
    UnexpectedShape { at: String },
    #[error("{0}")]
    Row(LegacyRowError),
    #[error("column {field} {reason}")]
    InvalidColumn {
        field: &'static str,
        reason: &'static str,
    },
    #[error("note path is not under the vault folder")]
    NoteOutsideVault,
    #[error("file name matches no known call folder file")]
    UnknownCallFile,
    #[error("note front matter {field} {reason}")]
    NoteFrontMatter {
        field: &'static str,
        reason: &'static str,
    },
    /// A line of the `## Transcript` section that is not `**[m:ss] Speaker:** text`.
    #[error("note transcript line {line} is not `**[m:ss] Speaker:** text`")]
    TranscriptLine { line: usize },
    #[error("note transcript's last line starts past the latest time lifefs stores")]
    TranscriptEnd,
    #[error("note transcript has more lines than lifefs stores")]
    TranscriptTooLong,
    #[error("note could not be read: {kind}")]
    NoteRead { kind: std::io::ErrorKind },
    #[error("note is not UTF-8 text")]
    NoteNotUtf8,
}

/// What a selected meeting's mc note gave its transcript (decision 99).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, IntoStaticStr, VariantArray)]
#[strum(serialize_all = "snake_case")]
pub(crate) enum NoteTranscriptOutcome {
    /// The transcript section was read into a transcript record.
    Read,
    /// mc wrote no note for the meeting.
    NoNote,
    /// The note is gone from the vault; a tombstone stands for it.
    NoteDeleted,
    /// The note has no `## Transcript` section.
    NoTranscriptSection,
    /// The note's front matter `meeting_id` names another mc row, or none.
    NoteForOtherMeeting,
    /// The note could not be read; a problem names the line or field.
    Unreadable,
}

impl ImportReport {
    #[must_use]
    pub fn added_total(&self) -> u64 {
        self.writes.values().map(|counts| counts.added).sum()
    }
}

#[derive(Default)]
pub(crate) struct ReportBuilder {
    writes: BTreeMap<RecordKind, WriteCounts>,
    skips: BTreeMap<(RecordKind, SkipReason), u64>,
    settings: SettingsMerge,
    found: CountsByPath,
    note_transcripts: BTreeMap<NoteTranscriptOutcome, u64>,
    problems: Vec<ImportProblem>,
}

impl ReportBuilder {
    pub(crate) fn record_write(&mut self, kind: RecordKind, outcome: WriteOutcome) {
        let counts = self.writes.entry(kind).or_default();
        match outcome {
            WriteOutcome::Inserted => counts.added += 1,
            WriteOutcome::Unchanged => counts.unchanged += 1,
            WriteOutcome::Conflict => counts.conflict += 1,
            WriteOutcome::Skipped(reason) => {
                counts.skipped += 1;
                *self.skips.entry((kind, reason)).or_default() += 1;
            }
        }
    }

    /// Adds `count` to a found path, creating it at 0 first so an empty tally still shows.
    pub(crate) fn count(&mut self, path: impl Into<String>, count: u64) {
        *self.found.entry(path.into()).or_default() += count;
    }

    pub(crate) fn settings(&mut self, merge: SettingsMerge) {
        self.settings = merge;
    }

    pub(crate) fn note_transcript(&mut self, outcome: NoteTranscriptOutcome) {
        *self.note_transcripts.entry(outcome).or_default() += 1;
    }

    pub(crate) fn problem(&mut self, location: impl Into<String>, kind: ProblemKind) {
        self.problems.push(ImportProblem {
            location: location.into(),
            kind,
        });
    }

    pub(crate) fn finish(mut self, baseline: Baseline) -> ImportReport {
        for kind in RecordKind::VARIANTS {
            self.writes.entry(*kind).or_default();
        }
        for outcome in NoteTranscriptOutcome::VARIANTS {
            self.note_transcripts.entry(*outcome).or_default();
        }
        let (baseline_source, checks) = match baseline {
            Baseline::CountsFile(expected) => (
                BaselineSource::CountsFile,
                self.counts_file_checks(&expected),
            ),
            Baseline::Selection => (BaselineSource::Selection, self.selection_checks()),
        };
        let is_pass = checks.iter().all(BaselineCheck::is_match)
            && self.writes.values().all(|counts| counts.conflict == 0)
            && self.problems.is_empty();
        ImportReport {
            writes: self.writes,
            skips: self.skips,
            settings: self.settings,
            baseline_source,
            baseline: checks,
            found: self.found,
            note_transcripts: self.note_transcripts,
            problems: self.problems,
            verdict: if is_pass {
                Verdict::Pass
            } else {
                Verdict::Fail
            },
        }
    }

    fn counts_file_checks(&self, expected: &CountsByPath) -> Vec<BaselineCheck> {
        let mut paths: Vec<&String> = expected.keys().chain(self.found.keys()).collect();
        paths.sort();
        paths.dedup();
        paths
            .into_iter()
            .map(|path| BaselineCheck {
                path: path.clone(),
                expected: expected.get(path).copied(),
                found: self.found.get(path).copied(),
            })
            .collect()
    }

    fn selection_checks(&self) -> Vec<BaselineCheck> {
        self.writes
            .iter()
            .map(|(kind, counts)| BaselineCheck {
                path: kind.as_str().to_owned(),
                expected: Some(self.selection_expected(*kind, counts)),
                found: Some(counts.added + counts.unchanged),
            })
            .collect()
    }

    /// The `counts.json` rule for a kind, applied to the found counts of the selection. A record
    /// the sink skipped is not expected to be stored; the skipped list accounts for it.
    fn selection_expected(&self, kind: RecordKind, counts: &WriteCounts) -> u64 {
        let offered = counts.added + counts.unchanged + counts.conflict;
        match kind {
            RecordKind::MeetLine => {
                self.found_sum("meet.lines_by_kind.") + self.found_at("meet.lines_without_kind")
            }
            RecordKind::HuddleLine => {
                self.found_sum("huddle.lines_by_event.")
                    + self.found_at("huddle.lines_without_event")
            }
            RecordKind::LegacyMeeting => self.found_at("jobs.rows"),
            RecordKind::MediaIndex => self.found_at("calls.folders"),
            RecordKind::Transcript | RecordKind::NoteTranscription => self
                .note_transcripts
                .get(&NoteTranscriptOutcome::Read)
                .copied()
                .unwrap_or(0)
                .saturating_sub(counts.skipped),
            RecordKind::CalendarMatchObservation
            | RecordKind::CalendarMatch
            | RecordKind::Extraction
            | RecordKind::SttCacheEntry
            | RecordKind::Projection
            | RecordKind::Tombstone
            | RecordKind::Secret => offered,
        }
    }

    fn found_at(&self, path: &str) -> u64 {
        self.found.get(path).copied().unwrap_or(0)
    }

    fn found_sum(&self, prefix: &str) -> u64 {
        self.found
            .iter()
            .filter(|(path, _)| path.starts_with(prefix))
            .map(|(_, count)| count)
            .sum()
    }
}
