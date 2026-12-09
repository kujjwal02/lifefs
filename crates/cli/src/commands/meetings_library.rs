//! `lifefs meetings list|show|transcript|delete`: the meeting library, with times in the
//! server's `time_zone`.

use std::io::Write;
use std::process::ExitCode;

use lifefs_core::{ClosedSet, MeetingId};
use lifefs_settings::ServerZone;
use lifefs_store::{
    MeetingDeletion, MeetingDetail, MeetingListQuery, MeetingMedia, MeetingSummary, Store,
    TranscriptPage,
};

use crate::registry::{Context, RunCommand};
use crate::shown_zone::server_zone;

#[derive(clap::Subcommand)]
pub(crate) enum MeetingsCommand {
    /// List meetings, newest first.
    List {
        /// Keeps meetings whose title holds this text.
        #[arg(long)]
        query: Option<String>,
        #[arg(long, default_value_t = 50, value_parser = clap::value_parser!(u32).range(1..=200))]
        limit: u32,
        #[arg(long, default_value_t = 0)]
        offset: u32,
    },
    /// Show one meeting: title, times, attendees, note revision, media state and open jobs.
    Show { meeting: MeetingId },
    /// Print transcript lines of one meeting.
    Transcript {
        meeting: MeetingId,
        #[arg(long, default_value_t = 0)]
        offset: u32,
        #[arg(long, default_value_t = 200, value_parser = clap::value_parser!(u32).range(1..=1000))]
        limit: u32,
    },
    /// Delete a meeting from the library. Refused while its call is live.
    Delete { meeting: MeetingId },
}

impl RunCommand for MeetingsCommand {
    async fn run(self, context: &Context) -> anyhow::Result<ExitCode> {
        let store = context.store().await?;
        let zone = server_zone(&store).await?;
        let out = std::io::stdout();
        match self {
            Self::List {
                query,
                limit,
                offset,
            } => {
                let query = MeetingListQuery {
                    title_text: query,
                    limit,
                    offset,
                };
                let page = store.list_meetings(&query).await?;
                write_list(&page.meetings, page.total_count, &zone, out.lock())?;
                Ok(ExitCode::SUCCESS)
            }
            Self::Show { meeting } => match store.meeting_detail(meeting).await? {
                Some(detail) => {
                    write_detail(&detail, &zone, out.lock())?;
                    Ok(ExitCode::SUCCESS)
                }
                None => Ok(no_such_meeting(meeting)),
            },
            Self::Transcript {
                meeting,
                offset,
                limit,
            } => match store.transcript_page(meeting, offset, limit).await? {
                Some(page) => {
                    write_transcript(&page, out.lock())?;
                    Ok(ExitCode::SUCCESS)
                }
                None => Ok(no_such_meeting(meeting)),
            },
            Self::Delete { meeting } => delete(&store, meeting).await,
        }
    }
}

fn no_such_meeting(meeting: MeetingId) -> ExitCode {
    eprintln!("no meeting {meeting}");
    ExitCode::FAILURE
}

async fn delete(store: &Store, meeting: MeetingId) -> anyhow::Result<ExitCode> {
    match store.delete_meeting(meeting).await? {
        Some(MeetingDeletion::Deleted) => {
            writeln!(std::io::stdout().lock(), "deleted {meeting}")?;
            Ok(ExitCode::SUCCESS)
        }
        Some(MeetingDeletion::RefusedLive) => {
            eprintln!("the call of {meeting} is live; stop it, then delete the meeting");
            Ok(ExitCode::FAILURE)
        }
        None => Ok(no_such_meeting(meeting)),
    }
}

fn title_text(summary: &MeetingSummary) -> &str {
    summary.title.as_deref().unwrap_or("(untitled)")
}

fn minutes_text(duration_ms: Option<u64>) -> String {
    duration_ms.map_or_else(|| "-".to_owned(), |ms| format!("{} min", ms / 60_000))
}

fn write_list(
    meetings: &[MeetingSummary],
    total_count: u64,
    zone: &ServerZone,
    mut out: impl Write,
) -> std::io::Result<()> {
    for summary in meetings {
        writeln!(
            out,
            "{:<36}  {:<12}  {:<29}  {:>8}  {}",
            summary.id,
            summary.source_kind.as_str(),
            zone.stamp(summary.started_at),
            minutes_text(summary.duration_ms),
            title_text(summary),
        )?;
    }
    writeln!(out, "{} of {total_count} meetings", meetings.len())
}

fn write_detail(
    detail: &MeetingDetail,
    zone: &ServerZone,
    mut out: impl Write,
) -> std::io::Result<()> {
    let summary = &detail.summary;
    writeln!(out, "meeting    {}", summary.id)?;
    writeln!(out, "title      {}", title_text(summary))?;
    writeln!(out, "source     {}", summary.source_kind.as_str())?;
    writeln!(out, "started    {}", zone.stamp(summary.started_at))?;
    writeln!(out, "length     {}", minutes_text(summary.duration_ms))?;
    writeln!(out, "attendees  {}", detail.attendee_names.join(", "))?;
    let revision = summary
        .note_revision
        .map_or_else(|| "none stored".to_owned(), |revision| revision.to_string());
    writeln!(out, "note rev   {revision}")?;
    writeln!(
        out,
        "note file  {}",
        detail.note_path.as_deref().unwrap_or("-")
    )?;
    let media = match detail.media {
        MeetingMedia::Untracked => "untracked",
        MeetingMedia::Tracked(state) => state.as_str(),
        MeetingMedia::Imported(imported) => imported.as_str(),
    };
    writeln!(out, "media      {media}")?;
    writeln!(out, "open jobs  {}", detail.pending_job_count)
}

fn write_transcript(page: &TranscriptPage, mut out: impl Write) -> std::io::Result<()> {
    for line in &page.lines {
        let seconds = line.start_ms / 1000;
        writeln!(
            out,
            "{:>5}  {:02}:{:02}:{:02}  {}: {}",
            line.seq,
            seconds / 3600,
            seconds / 60 % 60,
            seconds % 60,
            line.speaker,
            line.text,
        )?;
    }
    writeln!(out, "{} of {} lines", page.lines.len(), page.total_lines)
}
