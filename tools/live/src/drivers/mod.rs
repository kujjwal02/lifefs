//! Drivers: programs that act as a client, the worker or a person against the store, so a
//! scenario can reach a state no real client makes on demand. A scenario calls them in-process;
//! `lifefs-live drive` runs one against `DATABASE_URL`.

pub mod lease_drill;
pub mod pull_race;
pub mod seed_cli;
pub mod submit_call;
pub mod worker_step;

use std::path::PathBuf;

use lifefs_core::{JobId, JobKind, MeetingId};
use lifefs_store::Store;

use self::lease_drill::Drill;
use self::submit_call::{Bodies, MAX_CAPTIONS};
use self::worker_step::{CancelTiming, Llm};

#[derive(Debug, clap::Subcommand)]
pub enum Driver {
    /// Write a synthetic Meet call, its meeting and its input; prints the meeting id.
    SubmitCall {
        #[arg(long, default_value_t = MAX_CAPTIONS)]
        captions: usize,
        #[arg(long, value_enum, default_value_t = Bodies::Readable)]
        bodies: Bodies,
    },
    /// Act as the worker for one step of one meeting. Stop the server's worker first.
    Step {
        meeting: MeetingId,
        #[arg(value_parser = worker_step::parse_job_kind)]
        kind: JobKind,
        #[arg(long, value_enum, default_value_t = CancelTiming::Never)]
        cancel: CancelTiming,
        #[arg(long, value_enum, default_value_t = Llm::Unset)]
        llm: Llm,
        #[arg(long)]
        notes_folder: PathBuf,
    },
    /// A person's Cancel on one job.
    Cancel { job: i64 },
    /// Pause a google-calendar source during a slow pull; the pause must hold.
    PullRace,
    /// Lose a step's lease on purpose; the step must stop within 2 s.
    LeaseDrill {
        #[arg(value_enum)]
        drill: Drill,
    },
    /// One call, its meeting and one job in each of four states, for the CLI's live steps.
    SeedCli,
}

impl Driver {
    /// # Errors
    /// The driver's own error.
    pub async fn drive(self, store: &Store, database_url: &str) -> anyhow::Result<()> {
        match self {
            Self::SubmitCall { captions, bodies } => {
                submit_call::submit_call(store, captions, bodies)
                    .await
                    .map(|_meeting| ())
            }
            Self::Step {
                meeting,
                kind,
                cancel,
                llm,
                notes_folder,
            } => worker_step::step(store, meeting, kind, cancel, llm, notes_folder)
                .await
                .map(|_end| ()),
            Self::Cancel { job } => worker_step::cancel(store, JobId::from_i64(job)).await,
            Self::PullRace => pull_race::pull_race(store).await,
            Self::LeaseDrill { drill } => {
                lease_drill::lease_drill(store, database_url, drill).await
            }
            Self::SeedCli => seed_cli::seed_cli(store).await,
        }
    }
}
