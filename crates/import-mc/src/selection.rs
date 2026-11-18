//! Which mc meetings an import takes. A meeting's stream key (its log stem) also names its call
//! folder, so one set of stream keys selects the job row, the log lines and the call folder.
//!
//! Only rows of a [`LegacyInputKind`] are selected. mc's other input kind is skipped legacy
//! input (decision 41): neither mode imports its payloads or job rows.

use std::collections::BTreeSet;
use std::num::NonZeroUsize;
use std::path::Path;

use lifefs_core::legacy::LegacyInputKind;

use crate::error::ImportError;
use crate::jobs_db::{McRow, read_rows};
use crate::meetings::{input_file, timestamp};

/// The meetings an import takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MeetingSelection {
    /// Every meeting and every log, checked against `counts.json`.
    All,
    /// The n most recent meetings by start time, with their logs and call folders. The report
    /// checks what was stored against the counts of the selection.
    Recent(NonZeroUsize),
}

/// The streams one import reads.
pub(crate) enum StreamFilter {
    All,
    Only(BTreeSet<String>),
}

impl StreamFilter {
    pub(crate) async fn new(
        selection: MeetingSelection,
        jobs_db: &Path,
    ) -> Result<Self, ImportError> {
        match selection {
            MeetingSelection::All => Ok(Self::All),
            MeetingSelection::Recent(count) => {
                let rows = read_rows(jobs_db).await?;
                Ok(Self::Only(recent_streams(&rows, count)))
            }
        }
    }

    pub(crate) fn includes(&self, stream_key: &str) -> bool {
        match self {
            Self::All => true,
            Self::Only(streams) => streams.contains(stream_key),
        }
    }
}

/// The stream key of a row lifefs imports: `None` for skipped legacy input or a row whose
/// columns do not map, which the meeting import reports.
pub(crate) fn imported_stream(row: &McRow) -> Option<String> {
    let kind: LegacyInputKind = row.legacy.input_kind.parse().ok()?;
    input_file(kind, &row.input_path)
        .ok()
        .map(|(_, stream_key)| stream_key)
}

fn recent_streams(rows: &[McRow], count: NonZeroUsize) -> BTreeSet<String> {
    let mut dated: Vec<_> = rows
        .iter()
        .filter_map(|row| {
            let started_at = timestamp("started_at", &row.started_at).ok()?;
            Some((started_at, row.legacy.id, imported_stream(row)?))
        })
        .collect();
    // Newest first; the row id breaks a tie so the pick is stable.
    dated.sort_by_key(|(started_at, id, _)| std::cmp::Reverse((*started_at, *id)));
    dated
        .into_iter()
        .take(count.get())
        .map(|(_, _, stream_key)| stream_key)
        .collect()
}
