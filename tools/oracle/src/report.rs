//! The per-stage report file and the counts the terminal shows.

use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};

use jiff::Timestamp;
use serde::Serialize;

use crate::compare::{ExpectRule, Verdict};
use crate::stage::Stage;

/// `<scratch>/<UTC date>-oracle/`: the default clone location and the reports.
pub struct OracleDir {
    root: PathBuf,
}

impl OracleDir {
    pub fn for_today(scratch_dir: &Path) -> Self {
        let date = Timestamp::now().strftime("%Y-%m-%d").to_string();
        Self {
            root: scratch_dir.join(format!("{date}-oracle")),
        }
    }

    pub fn default_clone(&self) -> PathBuf {
        self.root.join("mc-data")
    }

    pub fn show_dir(&self) -> PathBuf {
        self.root.join("show")
    }

    /// Writes `<stage>.json` and returns its path.
    pub fn write_report(&self, report: &Report) -> std::io::Result<PathBuf> {
        std::fs::create_dir_all(&self.root)?;
        let path = self.root.join(format!("{}.json", report.stage.name()));
        let json = serde_json::to_vec_pretty(report).map_err(std::io::Error::other)?;
        std::fs::write(&path, json)?;
        Ok(path)
    }
}

/// One meeting, or one stored input that mc made no meeting of.
#[derive(Debug, Serialize)]
pub struct SubjectReport {
    /// mc's `meetings.id`, when a row exists.
    pub meeting_id: Option<i64>,
    /// The input below mc's data folder.
    pub input: Option<PathBuf>,
    /// What the reference side gave, with no transcript or note text.
    pub reference_note: String,
    #[serde(flatten)]
    pub verdict: Verdict,
}

#[derive(Debug, Default, Serialize)]
pub struct VerdictCounts {
    pub equal: usize,
    pub expected: usize,
    pub differs: usize,
    pub missing: usize,
    pub not_built: usize,
}

#[derive(Debug, Serialize)]
pub struct Report {
    pub stage: Stage,
    pub generated_at: Timestamp,
    pub expect_rules: Vec<ExpectRule>,
    pub counts: VerdictCounts,
    /// Subjects per reference note, such as `parsed` or mc's state label.
    pub reference_counts: BTreeMap<String, usize>,
    pub subjects: Vec<SubjectReport>,
}

impl Report {
    pub fn new(stage: Stage, expect_rules: &[ExpectRule], subjects: Vec<SubjectReport>) -> Self {
        let mut counts = VerdictCounts::default();
        let mut reference_counts = BTreeMap::new();
        for subject in &subjects {
            let slot = match subject.verdict {
                Verdict::Equal => &mut counts.equal,
                Verdict::Expected { .. } | Verdict::ExpectedMissing { .. } => &mut counts.expected,
                Verdict::Differs { .. } => &mut counts.differs,
                Verdict::Missing { .. } => &mut counts.missing,
                Verdict::NotBuilt => &mut counts.not_built,
            };
            *slot += 1;
            // Refusal reasons carry line numbers; the count groups them by kind.
            let group = subject
                .reference_note
                .split(':')
                .next()
                .unwrap_or_default()
                .to_owned();
            *reference_counts.entry(group).or_insert(0) += 1;
        }
        Self {
            stage,
            generated_at: Timestamp::now(),
            expect_rules: expect_rules.to_vec(),
            counts,
            reference_counts,
            subjects,
        }
    }

    /// Counts only. Never transcript, note or row text.
    pub fn write_counts(&self, out: &mut impl Write) -> std::io::Result<()> {
        let counts = &self.counts;
        writeln!(
            out,
            "{}: {} subjects, {} equal, {} expected, {} differ, {} missing, {} not built",
            self.stage.name(),
            self.subjects.len(),
            counts.equal,
            counts.expected,
            counts.differs,
            counts.missing,
            counts.not_built,
        )?;
        if counts.not_built > 0 {
            writeln!(out, "lifefs side: {}", self.stage.not_built_reason())?;
        }
        let reference = self
            .reference_counts
            .iter()
            .map(|(note, count)| format!("{note} {count}"))
            .collect::<Vec<_>>()
            .join(", ");
        writeln!(out, "reference side: {reference}")
    }
}
