//! `lifefs search "<words>"`: imported observations and meeting titles that match (decision 31).

use lifefs_core::ClosedSet;
use std::io::Write;
use std::process::ExitCode;

use lifefs_settings::ServerZone;
use lifefs_store::{SearchHit, SearchQuery, SearchTarget};

use crate::registry::{Context, RunCommand};
use crate::shown_zone::server_zone;

/// The store caps a page at this many hits.
const MAX_HITS: u32 = 200;

#[derive(clap::Args)]
pub(crate) struct Search {
    /// Words that must all appear. `"a phrase"` matches in order; a trailing `*` matches a prefix.
    #[arg(required = true, num_args = 1..)]
    words: Vec<String>,
    /// At most this many hits, 1 to 200.
    #[arg(long, default_value_t = 50, value_parser = clap::value_parser!(u32).range(1..=i64::from(MAX_HITS)))]
    limit: u32,
}

impl RunCommand for Search {
    async fn run(self, context: &Context) -> anyhow::Result<ExitCode> {
        let query = SearchQuery {
            text: self.words.join(" "),
            limit: Some(self.limit),
        };
        let store = context.store().await?;
        let zone = server_zone(&store).await?;
        let hits = store.search(&query).await?;
        write_hits(&hits, &zone, std::io::stdout().lock())?;
        Ok(ExitCode::SUCCESS)
    }
}

/// One line naming what matched with its time in the server zone, then the snippet with matches in `[ ]`.
fn write_hits(hits: &[SearchHit], zone: &ServerZone, mut out: impl Write) -> std::io::Result<()> {
    for hit in hits {
        match &hit.target {
            SearchTarget::MeetingTitle { id, started_at } => {
                writeln!(out, "{}  title  meeting {id}", zone.stamp(*started_at))?;
            }
            SearchTarget::Observation {
                source_kind,
                external_id,
                observed_at,
                meeting,
                ..
            } => {
                let meeting = meeting.map_or_else(String::new, |id| format!("  meeting {id}"));
                writeln!(
                    out,
                    "{}  {}  {external_id}{meeting}",
                    zone.stamp(*observed_at),
                    source_kind.as_str()
                )?;
            }
        }
        writeln!(out, "    {}", marked(&hit.snippet, &hit.highlights))?;
    }
    writeln!(out, "{} hits", hits.len())
}

/// `snippet` with `[` before and `]` after each highlight, on one line. Highlights are
/// `[start, end)` character offsets; offsets past the end are ignored.
fn marked(snippet: &str, highlights: &[[u32; 2]]) -> String {
    let mut text = String::with_capacity(snippet.len().saturating_add(highlights.len() * 2));
    for (index, character) in (0_u32..).zip(snippet.chars()) {
        if highlights.iter().any(|[start, _]| *start == index) {
            text.push('[');
        }
        text.push(match character {
            '\n' | '\r' => ' ',
            other => other,
        });
        if highlights
            .iter()
            .any(|[_, end]| *end == index.saturating_add(1))
        {
            text.push(']');
        }
    }
    text
}
