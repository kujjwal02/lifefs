//! The parity oracle. It runs meeting-capture's code and the lifefs code on one APFS clone of mc's
//! data folder and reports, per meeting, whether their outputs match. The terminal gets counts
//! only; transcript and note text stay in the report files and in `oracle show`.

mod clone;
mod compare;
mod engine;
mod legacy;
mod lifefs;
mod report;
mod show;
mod stage;

use std::io::Write as _;
use std::path::PathBuf;

use clap::{Parser, Subcommand};

use crate::clone::McClone;
use crate::compare::ExpectRule;
use crate::lifefs::Lifefs;
use crate::report::OracleDir;
use crate::show::Section;
use crate::stage::{MeetingFilter, Stage};

#[derive(Parser)]
#[command(
    name = "oracle",
    about = "Compare meeting-capture and lifefs output on cloned mc data"
)]
struct Cli {
    /// The `.scratch` folder. Reports go to `<scratch-dir>/<UTC date>-oracle/`.
    #[arg(long, global = true, default_value = ".scratch")]
    scratch_dir: PathBuf,
    /// An APFS clone of mc's data folder (`cp -c -R`). Default: `mc-data` in the report folder.
    #[arg(long, global = true)]
    mc_data: Option<PathBuf>,
    /// The lifefs store `lifefs import mc` wrote. The job-state stage reads it.
    #[arg(long, global = true, env = "DATABASE_URL", hide_env_values = true)]
    database_url: Option<String>,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Run one stage over every meeting, or one meeting, and write `<stage>.json`.
    Run {
        #[arg(long, value_enum)]
        stage: Stage,
        /// An mc meeting id (`meetings.id`). Without it, the stage runs over every meeting.
        #[arg(long)]
        meeting: Option<i64>,
        /// A known, intended difference to accept. Repeat for several rules.
        #[arg(long = "expect", value_enum)]
        expect_rules: Vec<ExpectRule>,
    },
    /// Write one meeting's section from both sides to files and diff them with difftastic.
    Show {
        /// An mc meeting id (`meetings.id`).
        meeting: i64,
        #[arg(value_enum)]
        section: Section,
    },
}

fn main() -> anyhow::Result<()> {
    let cli = Cli::parse();
    let oracle_dir = OracleDir::for_today(&cli.scratch_dir);
    let clone_path = cli.mc_data.unwrap_or_else(|| oracle_dir.default_clone());
    let clone = McClone::open(&clone_path)?;
    let stage = match &cli.command {
        Command::Run { stage, .. } => *stage,
        Command::Show { section, .. } => section.stage(),
    };
    let database_url = match (stage.reads_store(), cli.database_url.as_deref()) {
        (true, None) => anyhow::bail!(
            "the {} stage reads the lifefs store; pass --database-url or set DATABASE_URL",
            stage.name()
        ),
        (true, Some(url)) => Some(url),
        (false, _) => None,
    };
    let engine = Lifefs::open(&clone, database_url)?;
    let mut stdout = std::io::stdout().lock();
    match cli.command {
        Command::Run {
            stage,
            meeting,
            expect_rules,
        } => {
            let filter = meeting.map_or(MeetingFilter::Every, MeetingFilter::One);
            let report = stage.run(&clone, &engine, filter, &expect_rules)?;
            let report_path = oracle_dir.write_report(&report)?;
            report.write_counts(&mut stdout)?;
            writeln!(stdout, "report: {}", report_path.display())?;
        }
        Command::Show { meeting, section } => {
            let shown = show::show(&clone, &engine, &oracle_dir, meeting, section)?;
            shown.write_summary(&mut stdout)?;
        }
    }
    Ok(())
}
