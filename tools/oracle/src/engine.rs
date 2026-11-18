//! The lifefs side of each stage, as the oracle sees it. [`crate::lifefs::Lifefs`] implements
//! [`LifefsEngine`] with `lifefs-core::legacy::job_from_legacy` and the store state the mc
//! importer wrote.

use serde_json::Value;

use crate::clone::InputKind;
use crate::legacy::LegacyJobRow;

/// What one engine call gave back.
#[derive(Debug, Clone)]
pub enum EngineOutput {
    Produced(Value),
    /// The engine ran and refused the input. Holds a reason with no input text in it.
    Refused(String),
    /// lifefs has no code for this stage yet. The Meet and huddle parsers come in phase 2
    /// (decision 30).
    NotBuilt,
    /// lifefs holds nothing for this subject, such as a meeting the import skipped.
    Absent,
}

pub trait LifefsEngine {
    /// The transcript lifefs parses from one stored mc input, as JSON in mc's transcript shape.
    fn parse(&self, kind: InputKind, input: &[u8]) -> EngineOutput;

    /// Whether the store holds the lifefs meeting imported from this mc meeting.
    fn has_imported(&self, mc_meeting_id: i64) -> bool;

    /// The jobs `job_from_legacy` maps one mc row to: the state the import should create.
    fn jobs_from_legacy(&self, row: &LegacyJobRow) -> EngineOutput;

    /// The jobs the lifefs store holds for one imported mc meeting.
    fn imported_jobs(&self, mc_meeting_id: i64) -> EngineOutput;
}
