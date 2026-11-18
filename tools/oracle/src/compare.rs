//! Compares the reference output of a stage with the lifefs candidate, by JSON field path.

use serde::Serialize;

use crate::clone::InputKind;
use crate::engine::EngineOutput;
use crate::stage::Stage;

/// A named, intended difference between mc and lifefs. A pass-2 handoff that changes output on
/// purpose adds a variant and the paths it covers, so a known difference does not hide new ones.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, clap::ValueEnum)]
#[serde(rename_all = "kebab-case")]
pub enum ExpectRule {
    /// lifefs does not integrate `TranscripTonic` (decision 41). The oracle drops those rows and
    /// payloads when it reads mc's data, so no subject needs this rule; it keeps `--expect`
    /// valued until pass 2 adds rules.
    TranscriptonicSkipped,
}

impl ExpectRule {
    /// Whether this rule accepts a difference at `path` in `stage`.
    fn covers(self, _stage: Stage, _path: &str) -> bool {
        match self {
            ExpectRule::TranscriptonicSkipped => false,
        }
    }

    /// Whether this rule accepts a subject with no output on one side.
    fn accepts_missing(self, _input_kind: Option<InputKind>) -> bool {
        match self {
            ExpectRule::TranscriptonicSkipped => false,
        }
    }
}

/// What one side of a comparison held.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum SideStatus {
    Produced,
    Refused,
    NotBuilt,
    Absent,
}

impl From<&EngineOutput> for SideStatus {
    fn from(output: &EngineOutput) -> Self {
        match output {
            EngineOutput::Produced(_) => SideStatus::Produced,
            EngineOutput::Refused(_) => SideStatus::Refused,
            EngineOutput::NotBuilt => SideStatus::NotBuilt,
            EngineOutput::Absent => SideStatus::Absent,
        }
    }
}

/// One differing field, as a JSON pointer such as `/segments/12/text`.
#[derive(Debug, Clone, Serialize)]
pub struct DifferingPath {
    pub path: String,
    /// The rule that accepts this difference, if one does.
    pub expected_by: Option<ExpectRule>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "verdict", rename_all = "kebab-case")]
pub enum Verdict {
    /// Same JSON, or both sides refused the input.
    Equal,
    /// Every difference is accepted by an `--expect` rule.
    Expected {
        paths: Vec<DifferingPath>,
    },
    Differs {
        paths: Vec<DifferingPath>,
    },
    /// One side produced nothing to compare, and an `--expect` rule accepts that.
    ExpectedMissing {
        reference: SideStatus,
        candidate: SideStatus,
        expected_by: ExpectRule,
    },
    /// One side produced nothing to compare.
    Missing {
        reference: SideStatus,
        candidate: SideStatus,
    },
    /// lifefs has no code for this stage yet.
    NotBuilt,
}

impl Verdict {
    pub fn compare(
        stage: Stage,
        input_kind: Option<InputKind>,
        reference: &EngineOutput,
        candidate: &EngineOutput,
        expect_rules: &[ExpectRule],
    ) -> Self {
        match (reference, candidate) {
            (EngineOutput::Produced(reference), EngineOutput::Produced(candidate)) => {
                let paths: Vec<DifferingPath> = json_patch::diff(reference, candidate)
                    .0
                    .iter()
                    .map(|operation| {
                        let path = operation.path().to_string();
                        let expected_by = expect_rules
                            .iter()
                            .copied()
                            .find(|rule| rule.covers(stage, &path));
                        DifferingPath { path, expected_by }
                    })
                    .collect();
                if paths.is_empty() {
                    Verdict::Equal
                } else if paths.iter().all(|path| path.expected_by.is_some()) {
                    Verdict::Expected { paths }
                } else {
                    Verdict::Differs { paths }
                }
            }
            (EngineOutput::Refused(_), EngineOutput::Refused(_)) => Verdict::Equal,
            (_, EngineOutput::NotBuilt) => Verdict::NotBuilt,
            (reference, candidate) => {
                let (reference, candidate) = (reference.into(), candidate.into());
                match expect_rules
                    .iter()
                    .copied()
                    .find(|rule| rule.accepts_missing(input_kind))
                {
                    Some(expected_by) => Verdict::ExpectedMissing {
                        reference,
                        candidate,
                        expected_by,
                    },
                    None => Verdict::Missing {
                        reference,
                        candidate,
                    },
                }
            }
        }
    }
}
