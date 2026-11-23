//! The report as text for the terminal: counts, names and row ids only.

use std::fmt;

use lifefs_core::ClosedSet;

use super::{BaselineSource, ImportReport, Verdict};

fn field_list(fields: &[&'static str]) -> String {
    if fields.is_empty() {
        "none".to_owned()
    } else {
        fields.join(", ")
    }
}

fn count_text(count: Option<u64>) -> String {
    count.map_or_else(|| "-".to_owned(), |count| count.to_string())
}

impl ImportReport {
    /// Write outcomes per kind, then why the store skipped records.
    fn fmt_writes(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(
            formatter,
            "{:<28} {:>8} {:>10} {:>9} {:>8}",
            "record kind", "added", "unchanged", "conflict", "skipped"
        )?;
        for (kind, counts) in &self.writes {
            writeln!(
                formatter,
                "{:<28} {:>8} {:>10} {:>9} {:>8}",
                kind.as_str(),
                counts.added,
                counts.unchanged,
                counts.conflict,
                counts.skipped
            )?;
        }
        if !self.skips.is_empty() {
            writeln!(formatter)?;
            writeln!(formatter, "skipped by the store:")?;
            for ((kind, reason), count) in &self.skips {
                writeln!(formatter, "  {} {count}: {reason}", kind.as_str())?;
            }
        }
        writeln!(formatter)?;
        writeln!(
            formatter,
            "settings filled from mc: {}",
            field_list(&self.settings.filled)
        )?;
        writeln!(
            formatter,
            "settings kept in lifefs: {}",
            field_list(&self.settings.kept)
        )?;
        Ok(())
    }
}

impl fmt::Display for ImportReport {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.fmt_writes(formatter)?;
        writeln!(formatter)?;
        if self.baseline_source == BaselineSource::Selection {
            writeln!(
                formatter,
                "{:<44} {:>9}",
                "selection counts.json path", "found"
            )?;
            for (path, count) in &self.found {
                writeln!(formatter, "{path:<44} {count:>9}")?;
            }
            writeln!(formatter)?;
        }
        writeln!(formatter, "{:<44} {:>9}", "note transcript", "meetings")?;
        for (outcome, count) in &self.note_transcripts {
            let label: &'static str = outcome.into();
            writeln!(formatter, "{label:<44} {count:>9}")?;
        }
        writeln!(formatter)?;
        let (label, found) = match self.baseline_source {
            BaselineSource::CountsFile => ("counts.json path", "found"),
            BaselineSource::Selection => ("record kind", "stored"),
        };
        writeln!(formatter, "{label:<44} {:>9} {found:>9}", "expected")?;
        for check in &self.baseline {
            let mark = if check.is_match() { "" } else { "  MISMATCH" };
            writeln!(
                formatter,
                "{:<44} {:>9} {:>9}{mark}",
                check.path,
                count_text(check.expected),
                count_text(check.found)
            )?;
        }
        if !self.problems.is_empty() {
            writeln!(formatter)?;
            writeln!(formatter, "problems: {}", self.problems.len())?;
            for problem in &self.problems {
                writeln!(formatter, "  {}: {}", problem.location, problem.kind)?;
            }
        }
        let verdict = match self.verdict {
            Verdict::Pass => "pass",
            Verdict::Fail => "fail",
        };
        write!(formatter, "\nverdict: {verdict}")
    }
}
