//! Live run until the orchestration job calls `extract`: reads a transcript JSON file, extracts
//! through the claude-code runner, stores the run for a meeting and prints the verdict counts.
//! `lifefs check-quotes <meeting>` then lists every quote.
//!
//! `cargo run -p lifefs-extraction --example extraction_live -- --meeting <uuid>
//!  --transcript <file.json> [--my-name <name>] [--model sonnet]`, with `DATABASE_URL` set.

use std::io::Write as _;
use std::path::PathBuf;
use std::time::Duration;

use anyhow::Context as _;
use clap::Parser;
use lifefs_agents::{ClaudeCode, ClaudeModel, ClaudeProfile};
use lifefs_core::{InputRevision, MeetingId, Transcript};
use lifefs_extraction::{CallContext, ExtractionOutcome, TranscriptRead};
use lifefs_store::Store;
use sha2::{Digest as _, Sha256};

// mc gave one generation 20 minutes.
const DEADLINE: Duration = Duration::from_mins(20);

#[derive(Parser)]
struct Args {
    #[arg(long)]
    meeting: MeetingId,
    /// A core `Transcript` as JSON.
    #[arg(long)]
    transcript: PathBuf,
    #[arg(long)]
    my_name: Option<String>,
    #[arg(long, default_value = "sonnet")]
    model: ClaudeModel,
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let args = Args::parse();
    let database_url = std::env::var("DATABASE_URL").context("DATABASE_URL is not set")?;
    let store = Store::connect(&database_url).await?;
    let transcript: Transcript = serde_json::from_slice(
        &std::fs::read(&args.transcript)
            .with_context(|| format!("reading {}", args.transcript.display()))?,
    )
    .context("the transcript file is not a core Transcript")?;
    let runner = ClaudeCode::new(args.model, ClaudeProfile::Default);
    let context = CallContext {
        my_name: args.my_name.as_deref(),
        invitees: &[],
        glossary: &[],
    };
    let deadline = tokio::time::Instant::now() + DEADLINE;
    let run = lifefs_extraction::extract(&runner, &transcript, context, deadline).await;
    // Hashed as the transcribe step hashes the transcript it stores, so the run counts as made
    // from the meeting's transcript only when the file holds that transcript.
    let transcript_sha256 = Sha256::digest(serde_json::to_value(&transcript)?.to_string());
    let read = TranscriptRead {
        input_revision: InputRevision::FIRST,
        transcript_sha256: &transcript_sha256,
    };
    let id = lifefs_extraction::save(&store, args.meeting, read, &run).await?;
    let mut out = std::io::stdout().lock();
    write!(
        out,
        "extraction {id}  prompt {}  repair turns {}  ",
        run.prompt_version, run.repair_turns
    )?;
    match &run.outcome {
        ExtractionOutcome::Complete(extraction) => {
            let counts = extraction.verdict_counts();
            writeln!(
                out,
                "complete: exact {} neighbour {} fuzzy {} moved {} failed {}",
                counts.exact, counts.neighbour, counts.fuzzy, counts.moved, counts.failed
            )?;
        }
        ExtractionOutcome::Partial(failure) => {
            writeln!(out, "partial: {} ({failure})", failure.code())?;
        }
        ExtractionOutcome::Empty => writeln!(out, "empty transcript")?,
    }
    Ok(())
}
