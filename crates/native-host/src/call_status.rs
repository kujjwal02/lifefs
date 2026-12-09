//! The call status the extension shows in its popup and on its toolbar icon (decision 113,
//! protocol 11). The desktop owns the call state: it publishes one JSON file in the data folder
//! from the detector feed, and this host reads it, joins each call with the sessions it saw start
//! (the host alone knows which tab writes to which call), and sends `call_status` on the port.
//! The host keeps no call state of its own: a file the desktop stopped rewriting reads as no
//! calls, so a closed app never leaves a stale "recording" on the icon.
//! Behaviour from meeting-capture `crates/app/src/browser_calls.rs:727-760` at 9ea7e3a.

use std::fs;
use std::io::Write as _;
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::meet_lines::MeetLines;
use crate::video::is_video_heartbeat_due;

const FILE_NAME: &str = "extension-call-status.json";
/// Sessions one call names in `call_status`. A call has a tab or two; without a cap, many sessions
/// joined to one call could push the frame past the 1 MB a host may send, and the failed write
/// would end the port at every relay.
const MAX_SESSIONS_PER_CALL: usize = 64;

/// A file older than this was written by an app that is no longer running. The desktop rewrites
/// it at least every `VIDEO_STATUS_HEARTBEAT`.
const STALE_AFTER: Duration = Duration::from_secs(15);

/// What a call's caption detector says, as the popup words it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum StatusWord {
    Waiting,
    Recording,
    Problem,
    /// The extension stops reading captions and chat for the call's sessions while this holds.
    Stopped,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum CaptionSourceWord {
    Channel,
    Dom,
    None,
}

/// One caption problem the call had.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct ProblemStatus {
    /// The problem's code, such as `captions_off`.
    pub reason: String,
    pub reason_text: String,
    /// RFC 3339 UTC.
    pub at: String,
    /// The time as the user's zone shows it.
    pub at_label: String,
}

/// One Meet call as the desktop publishes it. `call_id` is the call's log id, which the host
/// matches with the id of each session's meeting.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct PublishedCall {
    pub call_id: String,
    pub title: Option<String>,
    pub state: StatusWord,
    pub reason: Option<String>,
    /// Text for the state: the problem's text while `state` is `problem`, else a
    /// phrase for the state.
    pub reason_text: String,
    /// RFC 3339 UTC.
    pub started_at: String,
    pub started_at_label: String,
    pub recording_since_label: Option<String>,
    #[ts(type = "number")]
    pub caption_count: u64,
    pub last_caption_at: Option<String>,
    pub caption_source: Option<CaptionSourceWord>,
    /// The last problems, oldest first.
    pub problems: Vec<ProblemStatus>,
    /// The app records this call and wants its Meet tab's video. The extension captures the tab
    /// while it holds, and stops after 10 s with no status.
    pub is_video_wanted: bool,
}

/// The file's content.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PublishedCalls {
    pub calls: Vec<PublishedCall>,
}

/// One call as the extension reads it: the published call and the tabs' sessions writing to it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS)]
#[ts(export)]
pub struct MeetCallStatus {
    pub session_ids: Vec<String>,
    #[serde(flatten)]
    pub call: PublishedCall,
}

/// Writes the desktop's published calls where the host reads them, whole or not at all.
///
/// # Errors
///
/// Returns the I/O error of the write or the rename.
pub fn publish(data_dir: &Path, published: &PublishedCalls) -> std::io::Result<()> {
    let file = file_in(data_dir);
    let staging = file.with_extension("json.tmp");
    // Titles and times of the user's calls: owner-only, whatever the umask says.
    let mut staged = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&staging)?;
    staged.write_all(&serde_json::to_vec(published).map_err(std::io::Error::other)?)?;
    // No fsync: the file is a heartbeat the host rejects after 15 s, so a copy lost to a crash
    // is stale anyway. The rename alone keeps a reader from seeing half a file.
    fs::rename(&staging, &file)
}

fn file_in(data_dir: &Path) -> PathBuf {
    data_dir.join(FILE_NAME)
}

/// What the host last sent on one port.
enum Sent {
    /// No `call_status` since the welcome.
    Nothing,
    At {
        calls: Vec<MeetCallStatus>,
        when: Instant,
    },
}

/// One port's reads of the published calls.
pub(crate) struct CallStatusReader {
    file: PathBuf,
    sent: Sent,
}

impl CallStatusReader {
    pub(crate) fn new(data_dir: &Path) -> Self {
        Self {
            file: file_in(data_dir),
            sent: Sent::Nothing,
        }
    }

    /// The calls to send now: the first read after the welcome, a change, or the heartbeat while
    /// a call wants video. `None` when the extension already has them.
    pub(crate) fn due(&mut self, lines: &MeetLines, now: Instant) -> Option<Vec<MeetCallStatus>> {
        let calls = self.read_calls(lines);
        let is_due = match &self.sent {
            Sent::Nothing => true,
            Sent::At { calls: sent, when } => {
                *sent != calls
                    || is_video_heartbeat_due(
                        calls.iter().any(|call| call.call.is_video_wanted),
                        now.saturating_duration_since(*when),
                    )
            }
        };
        if !is_due {
            return None;
        }
        self.sent = Sent::At {
            calls: calls.clone(),
            when: now,
        };
        Some(calls)
    }

    fn read_calls(&self, lines: &MeetLines) -> Vec<MeetCallStatus> {
        let Some(published) = self.read_published() else {
            return Vec::new();
        };
        published
            .calls
            .into_iter()
            .map(|call| MeetCallStatus {
                session_ids: lines
                    .sessions_of_call(&call.call_id)
                    .into_iter()
                    .take(MAX_SESSIONS_PER_CALL)
                    .collect(),
                call,
            })
            .collect()
    }

    fn read_published(&self) -> Option<PublishedCalls> {
        let age = fs::metadata(&self.file)
            .and_then(|meta| meta.modified())
            .ok()
            .and_then(|modified| SystemTime::now().duration_since(modified).ok())?;
        if age > STALE_AFTER {
            return None;
        }
        // A half-written or newer-layout file reads as no calls; the desktop rewrites it whole.
        let bytes = fs::read(&self.file).ok()?;
        serde_json::from_slice(&bytes).ok()
    }
}
