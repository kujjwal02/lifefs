//! `lifefs check-quotes <meeting> [--json]`: the verdict on every quote of a meeting's newest
//! extraction. Exits 1 when a quote failed or the extraction gave no notes.

use std::io::Write;
use std::process::ExitCode;

use lifefs_core::{ClosedSet, MeetingId};
use lifefs_extraction::{Extraction, QuoteVerdict, StoredExtraction, StoredOutcome};
use lifefs_settings::ServerZone;

use crate::registry::{Context, RunCommand};
use crate::shown_zone::server_zone;

#[derive(clap::Args)]
pub(crate) struct CheckQuotes {
    /// A meeting id (uuid).
    meeting: MeetingId,
    /// Print `{"checked":N,"failed":N}` only, for scripts.
    #[arg(long)]
    json: bool,
}

impl RunCommand for CheckQuotes {
    async fn run(self, context: &Context) -> anyhow::Result<ExitCode> {
        let store = context.store().await?;
        let zone = server_zone(&store).await?;
        let Some(stored) = lifefs_extraction::latest(&store, self.meeting).await? else {
            anyhow::bail!("meeting {} has no extraction", self.meeting);
        };
        let mut out = std::io::stdout().lock();
        let failed_count = match &stored.outcome {
            StoredOutcome::Complete(extraction) => {
                let failed_count = extraction.verdict_counts().failed;
                if self.json {
                    let counts = serde_json::json!({
                        "checked": extraction.quote_checks.len(),
                        "failed": failed_count,
                    });
                    writeln!(out, "{counts}")?;
                } else {
                    write_header(&stored, &zone, &mut out)?;
                    write_checks(extraction, &mut out)?;
                }
                failed_count
            }
            StoredOutcome::Partial { failure } => {
                anyhow::bail!(
                    "meeting {} has a partial extraction with no quotes ({})",
                    self.meeting,
                    failure.as_str()
                );
            }
            StoredOutcome::Empty => {
                anyhow::bail!("meeting {} has no spoken line, so no quotes", self.meeting);
            }
        };
        Ok(if failed_count == 0 {
            ExitCode::SUCCESS
        } else {
            ExitCode::FAILURE
        })
    }
}

fn write_header(
    stored: &StoredExtraction,
    zone: &ServerZone,
    out: &mut impl Write,
) -> std::io::Result<()> {
    writeln!(
        out,
        "extraction {}  {}  {} {}  prompt {}  repair turns {}",
        stored.id,
        zone.stamp(stored.recorded_at),
        stored.runner,
        stored.model,
        stored.prompt_version,
        stored.repair_turns,
    )
}

/// One line per quote: path, cited line, verdict and the line that holds it, then the quote.
/// Then the counts per verdict.
fn write_checks(extraction: &Extraction, out: &mut impl Write) -> std::io::Result<()> {
    for check in &extraction.quote_checks {
        let found = match check.verdict {
            QuoteVerdict::Exact { segment_id }
            | QuoteVerdict::Neighbour { segment_id }
            | QuoteVerdict::Fuzzy { segment_id }
            | QuoteVerdict::Moved { segment_id } => format!("[{segment_id}]"),
            QuoteVerdict::Failed => "-".to_owned(),
        };
        writeln!(
            out,
            "{:<9} [{}] -> {found:<6} {}  {:?}",
            check.verdict.as_str(),
            check.cited_segment_id,
            check.path,
            check.quote,
        )?;
    }
    let counts = extraction.verdict_counts();
    writeln!(
        out,
        "exact {}  neighbour {}  fuzzy {}  moved {}  failed {}  (items dropped {})",
        counts.exact,
        counts.neighbour,
        counts.fuzzy,
        counts.moved,
        counts.failed,
        extraction.dropped_item_count,
    )
}
