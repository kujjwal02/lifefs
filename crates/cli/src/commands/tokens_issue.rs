//! `lifefs tokens issue --scope <s>... --name <n> [--write-to <file>]`: mint an API token, print
//! it once or write it to a new owner-only file, and store only the SHA-256 of its secret
//! (decision 29).

use std::collections::BTreeSet;
use std::fs::File;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use anyhow::Context as _;
use lifefs_core::{ClosedSet, TokenScope, UnknownVariant};
use lifefs_store::{MintedToken, NewToken};

use crate::registry::{Context, RunCommand};

const MAX_NAME_CHARS: usize = 100;

#[derive(clap::Args)]
pub(crate) struct TokensIssue {
    /// What the token may do: `device`, `admin`, `agent_read`, `agent_control` or
    /// `main_window`. Repeat for more. `device` also adds a device with the token's name.
    #[arg(long = "scope", required = true, value_parser = parse_scope)]
    scopes: Vec<TokenScope>,
    /// A label for the token, such as `mac` or `cli`.
    #[arg(long, value_parser = parse_name)]
    name: String,
    /// Write the token to this new file, readable by its owner only, instead of printing it.
    /// The desktop reads `~/.config/lifefs/device.token` and `~/.config/lifefs/main-window.token`.
    #[arg(long, value_name = "FILE")]
    write_to: Option<PathBuf>,
}

/// Where the token text goes.
enum TokenOutput {
    Stdout,
    /// Created before the token is stored, so an existing file fails the command first.
    File {
        path: PathBuf,
        file: File,
    },
}

fn parse_scope(text: &str) -> Result<TokenScope, UnknownVariant> {
    text.parse()
}

fn parse_name(text: &str) -> Result<String, String> {
    let name = text.trim();
    if name.is_empty()
        || name.chars().count() > MAX_NAME_CHARS
        || name.chars().any(char::is_control)
    {
        return Err(format!(
            "--name must be 1 to {MAX_NAME_CHARS} characters with no control characters"
        ));
    }
    Ok(name.to_owned())
}

impl RunCommand for TokensIssue {
    async fn run(self, context: &Context) -> anyhow::Result<ExitCode> {
        let scopes: BTreeSet<TokenScope> = self.scopes.into_iter().collect();
        let minted = MintedToken::mint()?;
        let scope_names: Vec<&str> = scopes.iter().map(|scope| scope.as_str()).collect();
        let output = match self.write_to {
            None => TokenOutput::Stdout,
            Some(path) => TokenOutput::File {
                file: create_owner_only(&path)?,
                path,
            },
        };
        let issued = context
            .store()
            .await?
            .issue_token(&NewToken {
                scopes: scopes.clone(),
                label: self.name.clone(),
                secret_hash: minted.hash,
            })
            .await;
        let issued = match (issued, &output) {
            (Ok(issued), _) => issued,
            (Err(error), TokenOutput::File { path, .. }) => {
                // The file is still empty: no token was stored for it.
                let _removed = std::fs::remove_file(path);
                return Err(error.into());
            }
            (Err(error), TokenOutput::Stdout) => return Err(error.into()),
        };
        let (token, device) = (issued.id, issued.device);
        let mut out = std::io::stdout().lock();
        writeln!(
            out,
            "token {token} \"{}\", scopes {}{}",
            self.name,
            scope_names.join(", "),
            device.map_or_else(String::new, |id| format!(", device {id}")),
        )?;
        match output {
            TokenOutput::Stdout => {
                writeln!(out, "{}", minted.text)?;
                writeln!(out, "Shown once. The store keeps only its SHA-256.")?;
            }
            TokenOutput::File { path, mut file } => {
                writeln!(file, "{}", minted.text)?;
                file.sync_all()?;
                writeln!(
                    out,
                    "Written to {}, mode 600. The store keeps only its SHA-256.",
                    path.display()
                )?;
            }
        }
        Ok(ExitCode::SUCCESS)
    }
}

/// A new file only its owner can read or write. Its folder is made owner-only when missing.
fn create_owner_only(path: &Path) -> anyhow::Result<File> {
    use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _};
    if let Some(folder) = path
        .parent()
        .filter(|folder| !folder.as_os_str().is_empty())
    {
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(folder)
            .with_context(|| format!("could not create {}", folder.display()))?;
    }
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
        .with_context(|| format!("could not create {}; it must not exist yet", path.display()))
}
