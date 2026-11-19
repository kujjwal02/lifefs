//! The scenarios a handoff can list as live-test steps. Each declares what it needs from the kit;
//! the kit sets that up, runs it, and prints its evidence.

mod idle_drill;
mod pipeline_cancel;

use crate::drivers::lease_drill::{Drill, lease_drill};
use crate::drivers::pull_race::pull_race;
use crate::drivers::worker_step::Llm;
use crate::live::Live;
use crate::server::Timers;

#[derive(Debug, Clone, clap::Subcommand)]
pub enum Scenario {
    /// Postgres outage, Meet pause, and a same-code meeting during a pause, on a 30 s idle timeout.
    IdleDrill,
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
            Self::IdleDrill => "idle-drill",
            Self::PipelineCancel { .. } => "pipeline-cancel",
            Self::PullRace => "pull-race",
            Self::LeaseDrill { .. } => "lease-drill",
        }
    }

    #[must_use]
    pub fn needs(&self) -> Needs {
        match self {
            Self::IdleDrill => Needs::SharedServer(idle_drill::TIMERS),
            Self::PipelineCancel { .. } | Self::PullRace | Self::LeaseDrill { .. } => {
                Needs::OwnDatabase
            }
        }
    }

    /// # Errors
    /// The scenario's own error. Failed checks are recorded on `live` instead.
    pub async fn run(&self, live: &Live) -> anyhow::Result<()> {
        match self {
            Self::IdleDrill => idle_drill::run(live).await,
            Self::PipelineCancel { llm } => pipeline_cancel::run(live, *llm).await,
            Self::PullRace => pull_race(live.store()).await,
            Self::LeaseDrill { drill } => {
                lease_drill(live.store(), live.database_url(), *drill).await
            }
        }
    }
}
