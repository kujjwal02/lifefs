//! `lifefs-jobs purged-fragments`: the one-time delete of the video fragments purged calls left
//! (decision 119). `plan` is the dry run: it prints, by call folder and byte count, what `delete`
//! would remove, and writes that list to a file. `delete` asks Drive, through the lifefs server's
//! grant, that it still holds each call's `call.mp4`, then removes exactly the list in that file.

use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::Subcommand;
use lifefs_desktop_jobs::{
    ArchiveCheck, FragmentsPlan, FragmentsStay, PlannedDelete, delete_planned_fragments,
    plan_purged_fragments,
};
use lifefs_device_token::DeviceTokenFile;

#[derive(Subcommand)]
pub enum FragmentsRun {
    /// Lists what `delete` would remove and writes the list to `--plan`. Deletes nothing.
    Plan {
        /// The app's calls folder.
        #[arg(long, id = "fragments_calls_dir")]
        calls_dir: PathBuf,
        /// The file the list goes to.
        #[arg(long, id = "fragments_plan_out")]
        plan: PathBuf,
    },
    /// Deletes exactly the fragments the list in `--plan` names, of each call whose `call.mp4`
    /// Drive still holds.
    Delete {
        /// The app's calls folder. It must be the folder the plan was made in.
        #[arg(long, id = "fragments_delete_calls_dir")]
        calls_dir: PathBuf,
        /// The file `plan` wrote.
        #[arg(long, id = "fragments_plan_in")]
        plan: PathBuf,
        /// The lifefs server's base URL, which grants the Drive token.
        #[arg(long, id = "fragments_server")]
        server: String,
        /// A file that holds the device token.
        #[arg(long, id = "fragments_device_token_file")]
        device_token_file: PathBuf,
    },
}

pub fn run(command: FragmentsRun) -> ExitCode {
    let ran = match command {
        FragmentsRun::Plan { calls_dir, plan } => write_plan(&calls_dir, &plan),
        FragmentsRun::Delete {
            calls_dir,
            plan,
            server,
            device_token_file,
        } => delete(&calls_dir, &plan, &server, device_token_file),
    };
    match ran {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("lifefs-jobs: {message}");
            ExitCode::FAILURE
        }
    }
}

fn write_plan(calls_dir: &Path, plan_file: &Path) -> Result<(), String> {
    let plan = plan_purged_fragments(calls_dir).map_err(|error| error.to_string())?;
    let text = serde_json::to_vec_pretty(&plan).map_err(|error| error.to_string())?;
    std::fs::write(plan_file, text)
        .map_err(|error| format!("could not write {}: {error}", plan_file.display()))?;
    print_plan(&plan).map_err(|error| error.to_string())
}

fn print_plan(plan: &FragmentsPlan) -> std::io::Result<()> {
    let mut out = std::io::stdout().lock();
    writeln!(out, "would delete\tbytes\tfiles\tsegment folders kept")?;
    for call in &plan.calls {
        writeln!(
            out,
            "{}\t{}\t{}\t{}",
            call.call_folder.as_str(),
            call.fragments.bytes,
            call.fragments.file_count,
            call.fragments.kept_unplaced_segments.len()
        )?;
    }
    let total: u64 = plan.calls.iter().map(|call| call.fragments.bytes).sum();
    writeln!(out, "total\t{total}\t{} calls", plan.calls.len())?;
    for staying in &plan.staying {
        writeln!(
            out,
            "stays\t{}\t{}",
            staying.call_folder.as_str(),
            stay_words(staying.reason)
        )?;
    }
    Ok(())
}

fn delete(
    calls_dir: &Path,
    plan_file: &Path,
    server: &str,
    device_token_file: PathBuf,
) -> Result<(), String> {
    let text = std::fs::read(plan_file)
        .map_err(|error| format!("could not read {}: {error}", plan_file.display()))?;
    let plan: FragmentsPlan = serde_json::from_slice(&text)
        .map_err(|error| format!("{} is no fragment plan: {error}", plan_file.display()))?;
    let drive = ArchiveCheck::new(server, DeviceTokenFile::at(device_token_file))
        .map_err(|error| error.to_string())?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|error| error.to_string())?;
    let outcomes = runtime
        .block_on(delete_planned_fragments(&plan, calls_dir, &drive))
        .map_err(|error| error.to_string())?;
    let mut out = std::io::stdout().lock();
    let mut is_every_call_deleted = true;
    for (call_folder, outcome) in outcomes {
        let call_folder = call_folder.as_str();
        let line = match outcome {
            PlannedDelete::Deleted { freed } => {
                format!(
                    "deleted\t{call_folder}\t{}\t{}",
                    freed.bytes, freed.file_count
                )
            }
            PlannedDelete::NoLongerQualifies { reason } => {
                is_every_call_deleted = false;
                format!("kept\t{call_folder}\t{}", stay_words(reason))
            }
            PlannedDelete::OutsideCallsFolder => {
                is_every_call_deleted = false;
                format!("kept\t{call_folder}\toutside_calls_folder")
            }
            PlannedDelete::Busy => {
                is_every_call_deleted = false;
                format!("kept\t{call_folder}\tbusy")
            }
            PlannedDelete::Refused { kind } => {
                is_every_call_deleted = false;
                format!("kept\t{call_folder}\t{kind}")
            }
        };
        writeln!(out, "{line}").map_err(|error| error.to_string())?;
    }
    if is_every_call_deleted {
        Ok(())
    } else {
        Err("some planned calls kept their fragments; run plan again to see why".to_owned())
    }
}

/// Why a call folder stays, as the plan file names it. An untold placement adds the release
/// pass's reason after a colon.
fn stay_words(reason: FragmentsStay) -> String {
    match reason {
        FragmentsStay::PlacementUntold(kept) => format!("placement_untold:{kept}"),
        FragmentsStay::CallFileOnMac
        | FragmentsStay::KeptByPurge
        | FragmentsStay::NotPurged
        | FragmentsStay::NoVerifiedCopy
        | FragmentsStay::DriveCopyGone
        | FragmentsStay::NotInCallFile
        | FragmentsStay::PlacementUnrecorded
        | FragmentsStay::Unreadable => wire_name(reason),
    }
}

/// The name a unit variant has in the plan file.
fn wire_name(value: impl serde::Serialize) -> String {
    serde_json::to_value(value)
        .ok()
        .and_then(|value| value.as_str().map(str::to_owned))
        .unwrap_or_default()
}
