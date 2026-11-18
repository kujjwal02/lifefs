//! `oracle show`: one meeting's section from both sides, written to files and diffed with
//! difftastic on the user's request. The section text reaches the terminal only through `difft`.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::Value;

use crate::clone::McClone;
use crate::engine::{EngineOutput, LifefsEngine};
use crate::legacy;
use crate::report::OracleDir;
use crate::stage::{self, Stage, StageError};

/// A top-level transcript field for the parse stage, or the job state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum Section {
    Source,
    StartedAt,
    EndedAt,
    Platform,
    MeetingUrl,
    Title,
    SpeakerNaming,
    MySpeaker,
    Attendees,
    Segments,
    ChatMessages,
    SlackHuddle,
    /// The whole job state, from the job-state stage.
    Jobs,
}

impl Section {
    /// The JSON key the section reads, or `None` for the whole output.
    fn key(self) -> Option<&'static str> {
        match self {
            Section::Source => Some("source"),
            Section::StartedAt => Some("started_at"),
            Section::EndedAt => Some("ended_at"),
            Section::Platform => Some("platform"),
            Section::MeetingUrl => Some("meeting_url"),
            Section::Title => Some("title"),
            Section::SpeakerNaming => Some("speaker_naming"),
            Section::MySpeaker => Some("my_speaker"),
            Section::Attendees => Some("attendees"),
            Section::Segments => Some("segments"),
            Section::ChatMessages => Some("chat_messages"),
            Section::SlackHuddle => Some("slack_huddle"),
            Section::Jobs => None,
        }
    }

    pub fn stage(self) -> Stage {
        match self.key() {
            Some(_) => Stage::Parse,
            None => Stage::JobState,
        }
    }

    fn file_stem(self, meeting_id: i64) -> String {
        format!("m{meeting_id}-{}", self.key().unwrap_or("jobs"))
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ShowError {
    #[error(transparent)]
    Stage(#[from] StageError),
    #[error("cannot write the section files: {0}")]
    Write(#[from] std::io::Error),
}

/// Where the two section files went and how each side fared.
pub struct Shown {
    reference: SideFile,
    candidate: SideFile,
    has_run_difft: bool,
}

enum SideFile {
    Written(PathBuf),
    Absent(String),
}

pub fn show(
    clone: &McClone,
    engine: &impl LifefsEngine,
    oracle_dir: &OracleDir,
    meeting_id: i64,
    section: Section,
) -> Result<Shown, ShowError> {
    let (reference, candidate) = both_sides(clone, engine, meeting_id, section.stage())?;
    let show_dir = oracle_dir.show_dir();
    std::fs::create_dir_all(&show_dir)?;
    let stem = section.file_stem(meeting_id);
    let reference = write_side(&show_dir, &stem, "reference", &reference, section)?;
    let candidate = write_side(&show_dir, &stem, "candidate", &candidate, section)?;
    let has_run_difft = match (&reference, &candidate) {
        (SideFile::Written(left), SideFile::Written(right)) => {
            Command::new("difft").arg(left).arg(right).status()?;
            true
        }
        (SideFile::Written(_) | SideFile::Absent(_), SideFile::Absent(_))
        | (SideFile::Absent(_), SideFile::Written(_)) => false,
    };
    Ok(Shown {
        reference,
        candidate,
        has_run_difft,
    })
}

fn both_sides(
    clone: &McClone,
    engine: &impl LifefsEngine,
    meeting_id: i64,
    stage: Stage,
) -> Result<(EngineOutput, EngineOutput), StageError> {
    let unknown = StageError::UnknownMeeting {
        meeting_id,
        stage: stage.name(),
    };
    let rows = legacy::read_job_rows(&clone.job_store_path())?;
    let row = rows
        .into_iter()
        .find(|row| match row {
            Ok(row) => row.meeting_id == meeting_id,
            Err(rejected) => rejected.meeting_id == meeting_id,
        })
        .ok_or(unknown)?;
    match stage {
        Stage::JobState => Ok(stage::job_state_both(engine, &row)),
        Stage::Parse => {
            let input = row
                .as_ref()
                .ok()
                .and_then(|row| row.input_relative_path.clone())
                .and_then(|path| {
                    clone
                        .inputs()
                        .ok()?
                        .into_iter()
                        .find(|i| i.relative_path == path)
                })
                .ok_or(StageError::UnknownMeeting {
                    meeting_id,
                    stage: stage.name(),
                })?;
            Ok(stage::parse_both(clone, engine, &input))
        }
    }
}

fn write_side(
    show_dir: &Path,
    stem: &str,
    side: &str,
    output: &EngineOutput,
    section: Section,
) -> std::io::Result<SideFile> {
    let whole = match output {
        EngineOutput::Produced(whole) => whole,
        EngineOutput::Refused(reason) => return Ok(SideFile::Absent(format!("refused: {reason}"))),
        EngineOutput::NotBuilt => {
            return Ok(SideFile::Absent(
                section.stage().not_built_reason().to_owned(),
            ));
        }
        EngineOutput::Absent => return Ok(SideFile::Absent("absent".to_owned())),
    };
    let part = section
        .key()
        .map_or(Some(whole), |key| whole.get(key))
        .unwrap_or(&Value::Null);
    let path = show_dir.join(format!("{stem}.{side}.json"));
    let json = serde_json::to_vec_pretty(part).map_err(std::io::Error::other)?;
    std::fs::write(&path, json)?;
    Ok(SideFile::Written(path))
}

impl Shown {
    /// File paths and side states only; the section text is in the files.
    pub fn write_summary(&self, out: &mut impl Write) -> std::io::Result<()> {
        for (side, file) in [
            ("reference", &self.reference),
            ("candidate", &self.candidate),
        ] {
            match file {
                SideFile::Written(path) => writeln!(out, "{side}: {}", path.display())?,
                SideFile::Absent(reason) => writeln!(out, "{side}: {reason}")?,
            }
        }
        if !self.has_run_difft {
            writeln!(out, "difft not run: one side has no output")?;
        }
        Ok(())
    }
}
