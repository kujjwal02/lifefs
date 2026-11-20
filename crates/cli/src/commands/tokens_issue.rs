//! `lifefs tokens issue --scope <s>... --name <n> [--write-to <file>]`: mint an API token, print
//! it once or write it to a new owner-only file, and store only the SHA-256 of its secret
//! (decision 29).

use std::collections::BTreeSet;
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
    #[arg(long, value_name = "FILE")]
    write_to: Option<PathBuf>,
}

/// Where the token text goes.
enum TokenOutput {
    Stdout,
    /// Written and synced before the token is stored, so a file that exists or a failed write
    /// stores no token.
    File(PathBuf),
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
        // Opened first, so a missing or unreachable database leaves no token file behind.
        let store = context.store().await?;
        let output = match self.write_to {
            None => TokenOutput::Stdout,
            Some(path) => {
                write_owner_only(&path, &minted.text)?;
                TokenOutput::File(path)
            }
        };
        let issued = store
            .issue_token(&NewToken {
                scopes: scopes.clone(),
                label: self.name.clone(),
                secret_hash: minted.hash,
            })
            .await;
        let issued = match (issued, &output) {
            (Ok(issued), _) => issued,
            (Err(error), TokenOutput::File(path)) => {
                // No token was stored for the file's text, so it must not stay.
                let error = anyhow::Error::from(error);
                return Err(match std::fs::remove_file(path) {
                    Ok(()) => error,
                    Err(removal) => error.context(format!(
                        "the token was not stored; delete {} by hand ({removal})",
                        path.display()
                    )),
                });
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
            TokenOutput::File(path) => {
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

/// Owner-only modes need Unix permissions, as `lifefs mcp` does to read the file back.
#[cfg(not(unix))]
fn write_owner_only(path: &Path, _token: &str) -> anyhow::Result<()> {
    anyhow::bail!("--write-to {} needs Unix file modes", path.display())
}

/// Writes `token` to a new file only its owner can read or write, and syncs it. Its folder is
/// made owner-only when missing.
#[cfg(unix)]
fn write_owner_only(path: &Path, token: &str) -> anyhow::Result<()> {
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
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
        .with_context(|| format!("could not create {}; it must not exist yet", path.display()))?;
    let written = writeln!(file, "{token}").and_then(|()| file.sync_all());
    drop(file);
    written.map_err(|error| {
        // A partial token file is no use to anyone; the store has no token for it yet.
        let removed = std::fs::remove_file(path);
        let context = match removed {
            Ok(()) => format!("could not write {}", path.display()),
            Err(removal) => format!(
                "could not write {}, and could not delete it ({removal})",
                path.display()
            ),
        };
        anyhow::Error::from(error).context(context)
    })
}
