//! The stages the oracle runs. Each yields one reference and one candidate output per meeting.

use std::collections::BTreeMap;
use std::path::PathBuf;

use crate::clone::{CloneError, McClone, StoredInput};
use crate::compare::{ExpectRule, Verdict};
use crate::engine::{EngineOutput, LifefsEngine};
use crate::legacy::{self, JobStoreError, LegacyJobRow, RejectedRow};
use crate::report::{Report, SubjectReport};

/// The stages built so far, from the oracle table in `docs/port/method.md`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum, serde::Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Stage {
    /// Legacy parse of each stored input against the lifefs parser: transcript JSON equal.
    Parse,
    /// `job_from_legacy` of each `meetings` row against the state lifefs imported.
    JobState,
}

impl Stage {
    pub fn name(self) -> &'static str {
        match self {
            Stage::Parse => "parse",
            Stage::JobState => "job-state",
        }
    }

    /// Whether the stage compares against the lifefs store, so it needs a database URL.
    pub fn reads_store(self) -> bool {
        match self {
            Stage::Parse => false,
            Stage::JobState => true,
        }
    }

    /// Why a subject's lifefs side reports "not built".
    pub fn not_built_reason(self) -> &'static str {
        match self {
            Stage::Parse => "not built; the Meet and huddle parsers come in phase 2 (decision 30)",
            Stage::JobState => "not built",
        }
    }

    pub fn run(
        self,
        clone: &McClone,
        engine: &impl LifefsEngine,
        filter: MeetingFilter,
        expect_rules: &[ExpectRule],
    ) -> Result<Report, StageError> {
        let subjects = match self {
            Stage::Parse => parse_subjects(clone, engine, filter, expect_rules)?,
            Stage::JobState => job_state_subjects(clone, engine, filter, expect_rules)?,
        };
        if let MeetingFilter::One(meeting_id) = filter
            && subjects.is_empty()
        {
            return Err(StageError::UnknownMeeting {
                meeting_id,
                stage: self.name(),
            });
        }
        Ok(Report::new(self, expect_rules, subjects))
    }
}

/// Bulk mode, or the single-meeting mode a pass-2 manual run uses.
#[derive(Debug, Clone, Copy)]
pub enum MeetingFilter {
    Every,
    One(i64),
}

impl MeetingFilter {
    fn admits(self, meeting_id: Option<i64>) -> bool {
        match self {
            MeetingFilter::Every => true,
            MeetingFilter::One(wanted) => meeting_id == Some(wanted),
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum StageError {
    #[error(transparent)]
    Clone(#[from] CloneError),
    #[error(transparent)]
    JobStore(#[from] JobStoreError),
    #[error("mc meeting {meeting_id} has nothing to compare in the {stage} stage of this clone")]
    UnknownMeeting {
        meeting_id: i64,
        stage: &'static str,
    },
}

/// One subject per stored input. Inputs mc made no meeting of (short calls) still parse.
fn parse_subjects(
    clone: &McClone,
    engine: &impl LifefsEngine,
    filter: MeetingFilter,
    expect_rules: &[ExpectRule],
) -> Result<Vec<SubjectReport>, StageError> {
    let meeting_by_input = meeting_by_input(&legacy::read_job_rows(&clone.job_store_path())?);
    let mut subjects = Vec::new();
    for input in clone.inputs()? {
        let meeting_id = meeting_by_input.get(&input.relative_path).copied();
        if !filter.admits(meeting_id) {
            continue;
        }
        let (reference, candidate) = parse_both(clone, engine, &input);
        subjects.push(SubjectReport {
            meeting_id,
            input: Some(input.relative_path.clone()),
            reference_note: reference_note(&reference),
            verdict: Verdict::compare(
                Stage::Parse,
                Some(input.kind),
                &reference,
                &candidate,
                expect_rules,
            ),
        });
    }
    Ok(subjects)
}

/// The legacy and lifefs transcripts of one stored input.
pub fn parse_both(
    clone: &McClone,
    engine: &impl LifefsEngine,
    input: &StoredInput,
) -> (EngineOutput, EngineOutput) {
    match std::fs::read(clone.absolute(input)) {
        // Neither side can read the file, so neither parses it.
        Err(_) => (
            EngineOutput::Refused(legacy::ParseFailure::Unreadable.label()),
            EngineOutput::Refused(legacy::ParseFailure::Unreadable.label()),
        ),
        Ok(bytes) => {
            let reference = match legacy::parse(input.kind, &bytes) {
                Ok(transcript) => EngineOutput::Produced(transcript),
                Err(failure) => EngineOutput::Refused(failure.label()),
            };
            (reference, engine.parse(input.kind, &bytes))
        }
    }
}

fn meeting_by_input(rows: &[Result<LegacyJobRow, RejectedRow>]) -> BTreeMap<PathBuf, i64> {
    rows.iter()
        .filter_map(|row| row.as_ref().ok())
        .filter_map(|row| Some((row.input_relative_path.clone()?, row.meeting_id)))
        .collect()
}

/// One subject per `meetings` row the store imported, plus every `TranscripTonic` row, which the
/// import skips (decision 41). A sample import (decision 40) leaves the other rows out on purpose.
/// The reference is `job_from_legacy` of the row as mc reads it; the candidate is what the lifefs
/// store holds after the import.
fn job_state_subjects(
    clone: &McClone,
    engine: &impl LifefsEngine,
    filter: MeetingFilter,
    expect_rules: &[ExpectRule],
) -> Result<Vec<SubjectReport>, StageError> {
    let mut subjects = Vec::new();
    for row in legacy::read_job_rows(&clone.job_store_path())? {
        let (meeting_id, input_kind) = match &row {
            Ok(row) => (row.meeting_id, Some(row.input_kind)),
            Err(rejected) => (rejected.meeting_id, None),
        };
        if !filter.admits(Some(meeting_id)) || !engine.has_imported(meeting_id) {
            continue;
        }
        let (reference, candidate) = job_state_both(engine, &row);
        subjects.push(SubjectReport {
            meeting_id: Some(meeting_id),
            input: row
                .as_ref()
                .ok()
                .and_then(|row| row.input_relative_path.clone()),
            reference_note: match &row {
                Ok(row) => row.mc_state.to_owned(),
                Err(rejected) => format!("mc rejects column {}", rejected.column),
            },
            verdict: Verdict::compare(
                Stage::JobState,
                input_kind,
                &reference,
                &candidate,
                expect_rules,
            ),
        });
    }
    Ok(subjects)
}

/// The jobs lifefs should import for one row, and the jobs it did import.
pub fn job_state_both(
    engine: &impl LifefsEngine,
    row: &Result<LegacyJobRow, RejectedRow>,
) -> (EngineOutput, EngineOutput) {
    match row {
        Ok(row) => (
            engine.jobs_from_legacy(row),
            engine.imported_jobs(row.meeting_id),
        ),
        Err(rejected) => (
            EngineOutput::Refused(format!("mc rejects column {}", rejected.column)),
            engine.imported_jobs(rejected.meeting_id),
        ),
    }
}

/// A short, text-free note on what the reference side gave, for the report and the counts.
fn reference_note(reference: &EngineOutput) -> String {
    match reference {
        EngineOutput::Produced(_) => "parsed".to_owned(),
        EngineOutput::Refused(reason) => format!("refused: {reason}"),
        EngineOutput::NotBuilt => "not built".to_owned(),
        EngineOutput::Absent => "absent".to_owned(),
    }
}
