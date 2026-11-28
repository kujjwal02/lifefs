//! `lifefs transcribe <meeting>`: marks the meeting's call for speech-to-text in every window
//! (decision 121) and queues its transcribe step on a new revision. The mark stays, so a later
//! rerun keeps the speech transcript. No audio is sent again: the merge takes the words the Mac
//! already sent for each window, so English stretches stay heard on the Mac (decision 120).
//! A meeting whose call recorded no audio gets no mark: the mark would change nothing.

use std::io::Write as _;
use std::process::ExitCode;

use lifefs_core::MeetingId;
use lifefs_store::call_audio::{
    CallAudioPresence, TranscriptRerun, call_audio_presence, rerun_transcript_of_meeting,
};

use crate::registry::{Context, RunCommand};

#[derive(clap::Args)]
pub(crate) struct Transcribe {
    /// A meeting id (uuid).
    meeting: MeetingId,
}

impl RunCommand for Transcribe {
    async fn run(self, context: &Context) -> anyhow::Result<ExitCode> {
        let store = context.store().await?;
        match call_audio_presence(&store, self.meeting).await? {
            CallAudioPresence::NoMeeting => {
                anyhow::bail!("meeting {}: no such meeting", self.meeting)
            }
            CallAudioPresence::NoCall => {
                anyhow::bail!("meeting {}: the meeting has no call", self.meeting)
            }
            CallAudioPresence::NoCapture => {
                anyhow::bail!("meeting {}: its call has no call audio", self.meeting)
            }
            CallAudioPresence::Captured => {}
        }
        store.mark_speech_forced(self.meeting).await?;
        let (outcome, code) = match rerun_transcript_of_meeting(&store, self.meeting).await? {
            TranscriptRerun::Queued => ("transcribe queued", ExitCode::SUCCESS),
            TranscriptRerun::Held => (
                "the meeting's chain is cancelled; `lifefs retry` runs it",
                ExitCode::SUCCESS,
            ),
            TranscriptRerun::CallOpen => (
                "the call has not ended; its first transcribe reads the mark",
                ExitCode::SUCCESS,
            ),
            TranscriptRerun::NoCall | TranscriptRerun::NotDue => {
                ("no transcribe queued", ExitCode::FAILURE)
            }
        };
        writeln!(
            std::io::stdout().lock(),
            "meeting {}: speech-to-text forced; {outcome}",
            self.meeting
        )?;
        Ok(code)
    }
}
