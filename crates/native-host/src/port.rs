//! What the host knows of one extension port between frames.

use std::collections::HashSet;
use std::path::Path;
use std::time::Instant;

use crate::call_status::CallStatusReader;
use crate::caption_counters::CaptionCounters;
use crate::caption_events::{CaptionEventLog, FrameLayout, TelemetryFrame};
use crate::click_request::ClickRequests;
use crate::event::check_session_id;
use crate::extension_folder::folder_version;
use crate::meet_lines::MeetLines;
use crate::message::{HostMessage, PROTOCOL_VERSION};
use crate::presence::SeenNote;
use crate::relay::InFlight;
use crate::settings::{MeetSettings, SettingsReader};
use crate::video::TabVideos;

/// Most sessions a `hello` or `pages_away` list may name. A worker holds a handful; each id costs
/// an outbox read at the hello and a scan of the held list.
const MAX_SESSION_LIST: usize = 256;

/// The session ids of a `hello` or `pages_away` list that can name a session, each once, at most
/// `MAX_SESSION_LIST`. A list over the cap is cut and logged.
pub(crate) fn checked_session_list(session_ids: Vec<String>) -> Vec<String> {
    let listed = session_ids.len();
    let mut seen = HashSet::new();
    let checked: Vec<String> = session_ids
        .into_iter()
        .filter(|session_id| check_session_id(session_id).is_ok())
        .filter(|session_id| seen.insert(session_id.clone()))
        .take(MAX_SESSION_LIST)
        .collect();
    if checked.len() < listed {
        tracing::warn!(
            error.kind = "native_host.session_list_invalid",
            "a session list held invalid, repeated or too many session ids; they were skipped"
        );
    }
    checked
}

/// Whether the extension's hello opened the port.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum PortPhase {
    AwaitingHello,
    /// `settings_sent` is what the extension last heard from this port.
    Welcomed {
        settings_sent: MeetSettings,
    },
}

/// What the host knows of the port between frames.
pub(crate) struct Port {
    pub(crate) phase: PortPhase,
    /// Sessions this host saw in `hello` or in an event. A second Chrome profile runs a second
    /// host on the same outbox, and it must not take this host's stop requests.
    pub(crate) held_sessions: Vec<String>,
    /// The desktop's Stop and Resume requests this host sent and the worker has not confirmed.
    pub(crate) in_flight: InFlight,
    /// When the request relay last ran. `None` runs it at the next turn.
    pub(crate) last_relay: Option<Instant>,
    /// The Meet tab videos this port writes into call folders.
    pub(crate) tab_videos: TabVideos,
    /// The click requests this port wrote for its tab videos (decision 91).
    pub(crate) clicks: ClickRequests,
    /// When this port last told the outbox the extension is there.
    pub(crate) seen: SeenNote,
    /// Sessions this port refused as unjudged. The worker drops a session's queue at the first
    /// refusal, but events already in flight are refused too, and one log line per session says
    /// it all. A new host logs a session again.
    pub(crate) unjudged_sessions: HashSet<String>,
    caption_events: CaptionEventLog,
    caption_counters: CaptionCounters,
    /// The detector lines about the calls this port carries.
    pub(crate) lines: MeetLines,
    pub(crate) call_status: CallStatusReader,
    /// The desktop settings, read for each hello, appearance ask and settings check.
    pub(crate) settings: SettingsReader,
}

impl Port {
    pub(crate) fn new(data_dir: &Path, dump_dir: &Path) -> Self {
        Self {
            phase: PortPhase::AwaitingHello,
            held_sessions: Vec::new(),
            in_flight: InFlight::default(),
            last_relay: None,
            tab_videos: TabVideos::new(data_dir),
            clicks: ClickRequests::default(),
            seen: SeenNote::NotYet,
            unjudged_sessions: HashSet::new(),
            caption_events: CaptionEventLog::default(),
            caption_counters: CaptionCounters::new(dump_dir),
            lines: MeetLines::new(data_dir),
            call_status: CallStatusReader::new(data_dir),
            settings: SettingsReader::new(data_dir),
        }
    }

    pub(crate) const fn is_welcomed(&self) -> bool {
        match self.phase {
            PortPhase::AwaitingHello => false,
            PortPhase::Welcomed { .. } => true,
        }
    }

    pub(crate) fn hold(&mut self, session_id: &str) {
        if !self.held_sessions.iter().any(|held| held == session_id) {
            self.held_sessions.push(session_id.to_owned());
        }
    }

    /// Stops holding sessions whose call ended, so the stop poll stops querying once none is left.
    pub(crate) fn release_ended_sessions(&mut self) {
        let lines = &self.lines;
        self.held_sessions
            .retain(|session_id| !lines.has_ended(session_id));
    }

    /// Logs a tab's caption events and writes its channel counters into the call's metric rows.
    /// The hello is the version gate, as for events. A session whose call start this port did
    /// not see has no call to write rows for.
    pub(crate) fn take_telemetry(&mut self, telemetry: &TelemetryFrame) {
        if !self.is_welcomed() {
            return;
        }
        match self.caption_events.take(telemetry) {
            FrameLayout::Read => {}
            FrameLayout::Skipped => return,
        }
        if let Some(log_id) = self.lines.log_id_of(&telemetry.session_id) {
            self.caption_counters.take(telemetry, log_id);
        }
    }

    /// Answers a hello. Only a hello at this host's protocol opens the port.
    pub(crate) fn greet(
        &mut self,
        protocol: u32,
        sessions: &[String],
        data_dir: &Path,
    ) -> HostMessage {
        if protocol != PROTOCOL_VERSION {
            return HostMessage::ProtocolMismatch {
                host_protocol: PROTOCOL_VERSION,
                app_version: env!("CARGO_PKG_VERSION"),
                folder_version: folder_version(data_dir),
            };
        }
        for session_id in sessions {
            self.hold(session_id);
        }
        self.lines.note_connected(&self.held_sessions);
        let settings = self.settings.meet_settings();
        self.phase = PortPhase::Welcomed {
            settings_sent: settings.clone(),
        };
        HostMessage::Welcome {
            protocol: PROTOCOL_VERSION,
            app_version: env!("CARGO_PKG_VERSION"),
            folder_version: folder_version(data_dir),
            open_sessions: Vec::new(),
            settings,
        }
    }
}
