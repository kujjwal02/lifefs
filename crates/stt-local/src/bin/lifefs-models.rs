//! Install the speech and speaker models without the desktop app's Settings pane.

use anyhow::Result;
use clap::{Parser, Subcommand};
use lifefs_stt_local::{
    InstallProgress, ModelCatalogue, ModelId, ModelInstall, installed_model, uninstall,
};
use std::{
    io::Write,
    path::PathBuf,
    process::ExitCode,
    sync::{Arc, Mutex},
};
use tokio_util::sync::CancellationToken;

#[derive(Parser)]
#[command(
    name = "lifefs-models",
    about = "Installs and removes the speech and speaker models of this Mac"
)]
struct Arguments {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    Status {
        #[arg(long)]
        models: PathBuf,
    },
    Install {
        #[arg(long)]
        models: PathBuf,
        /// Repeat for several models. None installs Parakeet v3 and the VAD. The speaker models
        /// are pyannote-segmentation-3-0 and 3dspeaker-campplus-en.
        #[arg(long = "model")]
        model_ids: Vec<String>,
        #[arg(long)]
        archive: Option<PathBuf>,
    },
    Remove {
        #[arg(long)]
        models: PathBuf,
        #[arg(long)]
        model: String,
    },
}

#[tokio::main]
async fn main() -> ExitCode {
    match run(Arguments::parse()).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            // A closed stderr leaves the exit code as the one report.
            writeln!(std::io::stderr(), "{error:#}").ok();
            ExitCode::FAILURE
        }
    }
}

async fn run(arguments: Arguments) -> Result<()> {
    match arguments.command {
        Command::Status { models } => {
            let catalogue = ModelCatalogue::pinned()?;
            let mut stdout = std::io::stdout().lock();
            for model in catalogue.models() {
                writeln!(
                    stdout,
                    "{} {}",
                    model.id.as_str(),
                    state_name(installed_model(&models, model.id))
                )?;
            }
        }
        Command::Install {
            models,
            model_ids,
            archive,
        } => {
            let selected = if model_ids.is_empty() {
                ModelId::SPEECH_SET.to_vec()
            } else {
                model_ids
                    .iter()
                    .map(|id| ModelId::parse(id))
                    .collect::<Result<Vec<_>, _>>()?
            };
            if archive.is_some() && selected.len() != 1 {
                anyhow::bail!("--archive requires exactly one --model");
            }
            let progress = printed_progress();
            for id in selected {
                let installer = lifefs_stt_local::Installer::new(&models)?;
                let (cancel, progress) = (CancellationToken::new(), Arc::clone(&progress));
                match archive.as_deref() {
                    Some(archive) => {
                        installer
                            .install_from_archive(id, archive, cancel, progress)
                            .await?;
                    }
                    None => installer.install(id, cancel, progress).await?,
                }
            }
        }
        Command::Remove { models, model } => uninstall(ModelId::parse(&model)?, &models).await?,
    }
    Ok(())
}

/// Prints each new install state on its own line, as the state changes.
fn printed_progress() -> InstallProgress {
    let last = Mutex::new(None);
    Arc::new(move |state| {
        if let Ok(mut previous) = last.lock()
            && previous.as_ref() != Some(&state)
        {
            if writeln!(std::io::stdout().lock(), "{}", state_name(state)).is_err() {
                return;
            }
            *previous = Some(state);
        }
    })
}

fn state_name(state: ModelInstall) -> &'static str {
    match state {
        ModelInstall::NotInstalled => "not_installed",
        ModelInstall::Downloading { .. } => "downloading",
        ModelInstall::Verifying => "verifying",
        ModelInstall::Installed => "installed",
        ModelInstall::Failed { .. } => "failed",
        ModelInstall::Cancelled => "cancelled",
    }
}
