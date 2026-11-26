//! `lifefs transcribe <meeting>`: marks the meeting's call for speech-to-text in every window
//! (decision 121) and queues its transcribe step on a new revision. The mark stays, so a later
//! rerun keeps the speech transcript. No audio is sent again: the merge takes the words the Mac
//! already sent for each window, so English stretches stay heard on the Mac (decision 120).

use std::io::Write as _;
use std::process::ExitCode;

use lifefs_core::MeetingId;
use lifefs_store::call_audio::{TranscriptRerun, rerun_transcript_of_meeting};

use crate::registry::{Context, RunCommand};

#[derive(clap::Args)]
pub(crate) struct Transcribe {
    /// A meeting id (uuid).
    meeting: MeetingId,
}

impl RunCommand for Transcribe {
    async fn run(self, context: &Context) -> anyhow::Result<ExitCode> {
        let store = context.store().await?;
        store.mark_speech_forced(self.meeting).await?;
        let rerun = rerun_transcript_of_meeting(&store, self.meeting).await?;
        let outcome = match rerun {
            TranscriptRerun::Queued => "transcribe queued",
            TranscriptRerun::Held => "the meeting's chain is cancelled; `lifefs retry` runs it",
            TranscriptRerun::CallOpen => "the call has not ended; its first transcribe reads the mark",
            TranscriptRerun::NoCall | TranscriptRerun::NotDue => "no transcribe queued",
        };
        writeln!(
            std::io::stdout().lock(),
            "meeting {}: speech-to-text forced; {outcome}",
            self.meeting
        )?;
        Ok(ExitCode::SUCCESS)
    }
}
