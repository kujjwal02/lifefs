//! `lifefs tokens issue --scope <s>... --name <n>`: mint an API token, print it once, store only
//! the SHA-256 of its secret (decision 29).

use std::collections::BTreeSet;
use std::io::Write as _;
use std::process::ExitCode;

use lifefs_core::{ClosedSet, TokenScope, UnknownVariant};
use lifefs_store::{MintedToken, NewToken};

use crate::registry::{Context, RunCommand};

const MAX_NAME_CHARS: usize = 100;

#[derive(clap::Args)]
pub(crate) struct TokensIssue {
    /// What the token may do: `device`, `admin`, `agent_read` or `agent_control`. Repeat for
    /// more. `device` also adds a device with the token's name.
    #[arg(long = "scope", required = true, value_parser = parse_scope)]
    scopes: Vec<TokenScope>,
    /// A label for the token, such as `mac` or `cli`.
    #[arg(long, value_parser = parse_name)]
    name: String,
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
        let issued = context
            .store()
            .await?
            .issue_token(&NewToken {
                scopes: scopes.clone(),
                label: self.name.clone(),
                secret_hash: minted.hash,
            })
            .await?;
        let (token, device) = (issued.id, issued.device);
        let mut out = std::io::stdout().lock();
        writeln!(
            out,
            "token {token} \"{}\", scopes {}{}",
            self.name,
            scope_names.join(", "),
            device.map_or_else(String::new, |id| format!(", device {id}")),
        )?;
        writeln!(out, "{}", minted.text)?;
        writeln!(out, "Shown once. The store keeps only its SHA-256.")?;
        Ok(ExitCode::SUCCESS)
    }
}
