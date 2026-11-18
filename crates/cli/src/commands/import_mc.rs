//! `lifefs import mc --data-dir <backup> --secrets-key <file> [--recent <n>]`: load a meeting-capture S0 backup into the store.

use std::io::Write as _;
use std::num::NonZeroUsize;
use std::path::PathBuf;
use std::process::ExitCode;

use lifefs_import_mc::{ImportSink, MeetingSelection, Verdict, import_mc};
use lifefs_settings::{SecretKey, SettingsService};
use lifefs_store_import_mc::McImportSink;

use crate::registry::{Context, RunCommand};

#[derive(clap::Args)]
pub(crate) struct ImportMc {
    /// An S0 backup folder from `just mc-backup`: `mc/`, one `mc-jobs-*.sqlite`, `counts.json`.
    #[arg(long)]
    data_dir: PathBuf,
    /// The key file that seals imported secrets: the server config's `secrets_key_path`.
    #[arg(long)]
    secrets_key: PathBuf,
    /// Import only the n most recent meetings and what they link to. Without it, everything.
    #[arg(long)]
    recent: Option<NonZeroUsize>,
}

impl ImportMc {
    /// Imports into `sink`, prints the report, and fails when its verdict fails. A second run
    /// over the same backup writes nothing new.
    pub(crate) async fn run_into(self, sink: &mut impl ImportSink) -> anyhow::Result<ExitCode> {
        if !self.data_dir.is_dir() {
            anyhow::bail!("backup folder {} does not exist", self.data_dir.display());
        }
        let selection = self
            .recent
            .map_or(MeetingSelection::All, MeetingSelection::Recent);
        let report = import_mc(&self.data_dir, selection, sink).await?;
        writeln!(std::io::stdout().lock(), "{report}")?;
        Ok(match report.verdict {
            Verdict::Pass => ExitCode::SUCCESS,
            Verdict::Fail => ExitCode::FAILURE,
        })
    }
}

impl RunCommand for ImportMc {
    async fn run(self, context: &Context) -> anyhow::Result<ExitCode> {
        let store = context.store().await?;
        let key_path = self.secrets_key.clone();
        let key = tokio::task::spawn_blocking(move || SecretKey::load(&key_path)).await??;
        let settings = SettingsService::new(store.clone(), key);
        let mut sink = McImportSink::new(&store, &settings);
        self.run_into(&mut sink).await
    }
}
