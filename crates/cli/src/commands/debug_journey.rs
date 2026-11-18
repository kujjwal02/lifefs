//! `lifefs debug journey <id>`: a call's meetings, its observations per source and each job's
//! transitions, in IST. Phase 1 shows the `observed` and job stages only.

use std::io::Write;
use std::process::ExitCode;

use lifefs_core::{ClosedSet, MeetingId};
use lifefs_store::{Journey, JourneySubject};

use crate::ist::ist_time;
use crate::registry::{Context, RunCommand};

#[derive(clap::Args)]
pub(crate) struct DebugJourney {
    /// A meeting id (uuid) or a call id (the call's log name).
    #[arg(value_parser = parse_subject)]
    subject: JourneySubject,
}

fn parse_subject(text: &str) -> Result<JourneySubject, String> {
    if let Ok(meeting) = text.parse::<MeetingId>() {
        return Ok(JourneySubject::Meeting(meeting));
    }
    if text.is_empty() || text.chars().any(char::is_control) {
        return Err(format!("{text:?} is neither a meeting id nor a call id"));
    }
    Ok(JourneySubject::Call(text.to_owned()))
}

impl RunCommand for DebugJourney {
    async fn run(self, context: &Context) -> anyhow::Result<ExitCode> {
        let journey = context.store().await?.journey(&self.subject).await?;
        write_journey(&journey, std::io::stdout().lock())?;
        Ok(ExitCode::SUCCESS)
    }
}

fn write_journey(journey: &Journey, mut out: impl Write) -> std::io::Result<()> {
    writeln!(out, "call {}", journey.stream_key)?;
    for meeting in &journey.meetings {
        writeln!(
            out,
            "  meeting {}  started {}  revision {}  {}",
            meeting.id,
            ist_time(meeting.started_at),
            meeting.input_revision.as_i64(),
            meeting.title.as_deref().unwrap_or("(no title)"),
        )?;
    }
    writeln!(out, "observed")?;
    if journey.observations.is_empty() {
        writeln!(out, "  no observations")?;
    }
    for source in &journey.observations {
        writeln!(
            out,
            "  {:<14}  {:>6} lines  observed {} to {}  received {} to {}",
            source.source_kind.as_str(),
            source.count,
            ist_time(source.first_observed_at),
            ist_time(source.last_observed_at),
            ist_time(source.first_received_at),
            ist_time(source.last_received_at),
        )?;
    }
    writeln!(out, "jobs")?;
    if journey.jobs.is_empty() {
        writeln!(out, "  no jobs")?;
    }
    for job in &journey.jobs {
        writeln!(
            out,
            "  job {} {}: {}",
            job.job.job,
            job.job.kind.as_str(),
            job.job.progress.state.kind().as_str()
        )?;
        for step in &job.transitions {
            writeln!(
                out,
                "    {}  {} -> {}  ({})",
                ist_time(step.at),
                step.from.as_str(),
                step.to.as_str(),
                step.cause.as_str()
            )?;
        }
    }
    Ok(())
}
