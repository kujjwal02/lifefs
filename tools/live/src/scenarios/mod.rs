//! The scenarios a handoff can list as live-test steps. Each declares what it needs from the kit;
//! the kit sets that up, runs it, and prints its evidence.

mod call_audio;
mod chrome_browser;
mod idle_drill;
mod late_title;
mod meet_chrome;
mod meet_session;
mod pause_gate;
mod pipeline_cancel;

use crate::drivers::lease_drill::{Drill, lease_drill};
use crate::drivers::pull_race::pull_race;
use crate::drivers::worker_step::Llm;
use crate::live::Live;
use crate::server::Timers;

#[derive(Debug, Clone, clap::Subcommand)]
pub enum Scenario {
    /// Phase 3 server path: call-audio lines posted by a device join the call of their key and
    /// time, `transcripts_complete` reruns the transcript step, speech fills the window with no
    /// captions, a second upload changes nothing, and the next day's call takes no speech.
    CallAudio,
    /// Postgres outage, then decision 54 on a 30 s idle timeout: a paused call stays open on
    /// heartbeats, a meeting that ends in a pause ends at once, a second tab joins, and a same-code
    /// meeting opens a new call after a deliberate end but rejoins a dropped one.
    IdleDrill,
    /// A Meet title withheld during a pause arrives after the call ended and out of order: the
    /// call, its meeting and the search title end on the last title said.
    LateTitle,
    /// Phase 2 E4 and E5 through the real extension in headless Chromium on a fake Meet page:
    /// no seq gap through a server SIGKILL and restart; reload, Leave, tab close, and a tab crash
    /// that ends idle and rejoins, on a 30 s idle timeout.
    MeetChrome,
    /// The host's pause gate: caption, chat and roster lines are refused during a pause, heartbeats
    /// are stored.
    PauseGate,
    /// Cancel and hold in the meeting pipeline, with the kit as the worker.
    PipelineCancel {
        #[arg(long, value_enum, default_value_t = Llm::Unset)]
        llm: Llm,
    },
    /// A pause during a google-calendar pull holds.
    PullRace,
    /// A step whose lease is lost stops within 2 s.
    LeaseDrill {
        #[arg(value_enum)]
        drill: Drill,
    },
}

/// What a scenario needs from the kit.
#[derive(Debug, Clone, Copy)]
pub enum Needs {
    /// The batch's server and database, on these timers. The kit restarts the server when the
    /// timers differ from the running ones.
    SharedServer(Timers),
    /// A database of its own and no server: the scenario acts as the worker, breaks a table, or
    /// cancels every job, which would disturb the steps after it.
    OwnDatabase,
}

impl Scenario {
    #[must_use]
    pub fn name(&self) -> &'static str {
        match self {
            Self::CallAudio => "call-audio",
            Self::IdleDrill => "idle-drill",
            Self::LateTitle => "late-title",
            Self::MeetChrome => "meet-chrome",
            Self::PauseGate => "pause-gate",
            Self::PipelineCancel { .. } => "pipeline-cancel",
            Self::PullRace => "pull-race",
            Self::LeaseDrill { .. } => "lease-drill",
        }
    }

    #[must_use]
    pub fn needs(&self) -> Needs {
        match self {
            Self::CallAudio => Needs::SharedServer(call_audio::TIMERS),
            Self::IdleDrill => Needs::SharedServer(idle_drill::TIMERS),
            Self::LateTitle => Needs::SharedServer(late_title::TIMERS),
            Self::MeetChrome => Needs::SharedServer(meet_chrome::TIMERS),
            Self::PauseGate => Needs::SharedServer(pause_gate::TIMERS),
            Self::PipelineCancel { .. } | Self::PullRace | Self::LeaseDrill { .. } => {
                Needs::OwnDatabase
            }
        }
    }

    /// # Errors
    /// The scenario's own error. Failed checks are recorded on `live` instead.
    pub async fn run(&self, live: &Live) -> anyhow::Result<()> {
        match self {
            Self::CallAudio => call_audio::run(live).await,
            Self::IdleDrill => idle_drill::run(live).await,
            Self::LateTitle => late_title::run(live).await,
            Self::MeetChrome => meet_chrome::run(live).await,
            Self::PauseGate => pause_gate::run(live).await,
            Self::PipelineCancel { llm } => pipeline_cancel::run(live, *llm).await,
            Self::PullRace => pull_race(live.store()).await,
            Self::LeaseDrill { drill } => {
                lease_drill(live.store(), live.database_url(), *drill).await
            }
        }
    }
}
