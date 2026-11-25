//! `lifefs tokens issue --scope <s>... --name <n> [--write-to <file>]`: mint an API token, print
//! it once or write it to a new owner-only file, and store only the SHA-256 of its secret
//! (decision 29).

use std::collections::BTreeSet;
use std::io::Write as _;
use std::path::PathBuf;
use std::process::ExitCode;

use lifefs_core::{ClosedSet, TokenScope, UnknownVariant};
use lifefs_device_token::DeviceTokenFile;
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

/// Where the token text went.
enum TokenOutput {
    Stdout { text: String },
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
        let scope_names: Vec<&str> = scopes.iter().map(|scope| scope.as_str()).collect();
        // Opened first, so a missing or unreachable database leaves no token file behind.
        let store = context.store().await?;
        let (issued, output) = match self.write_to {
            None => {
                let minted = MintedToken::mint()?;
                let issued = store
                    .issue_token(&NewToken {
                        scopes: scopes.clone(),
                        label: self.name.clone(),
                        secret_hash: minted.hash,
                    })
                    .await?;
                (issued, TokenOutput::Stdout { text: minted.text })
            }
            Some(path) => {
                let file = DeviceTokenFile::at(path.clone());
                let issued = store
                    .issue_token_to_file(scopes.clone(), self.name.clone(), &file)
                    .await?;
                (issued, TokenOutput::File(path))
            }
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
            TokenOutput::Stdout { text } => {
                writeln!(out, "{text}")?;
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
