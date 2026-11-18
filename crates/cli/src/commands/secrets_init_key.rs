//! `lifefs secrets init-key <path>`: create the key file that seals stored secrets (decision 28).

use std::io::Write as _;
use std::path::PathBuf;
use std::process::ExitCode;

use lifefs_settings::SecretKey;

use crate::registry::{Context, RunCommand};

#[derive(clap::Args)]
pub(crate) struct SecretsInitKey {
    /// Where to write the key. The server config's `secrets_key_path` names the same file.
    path: PathBuf,
}

impl RunCommand for SecretsInitKey {
    async fn run(self, _context: &Context) -> anyhow::Result<ExitCode> {
        // The write ends with an fsync, so it runs off the async thread.
        let path = self.path.clone();
        tokio::task::spawn_blocking(move || SecretKey::create_file(&path)).await??;
        writeln!(
            std::io::stdout().lock(),
            "created secrets key {} (mode 0600). Back it up: secrets sealed with it cannot be \
             opened without it.",
            self.path.display()
        )?;
        Ok(ExitCode::SUCCESS)
    }
}
