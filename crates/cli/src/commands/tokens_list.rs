//! `lifefs tokens list`: every API token with its scopes, device, creation time in the server's
//! `time_zone` and status. Never the hash.

use std::io::Write;
use std::process::ExitCode;

use lifefs_core::ClosedSet;
use lifefs_settings::ServerZone;
use lifefs_store::{TokenListing, TokenStatus};

use crate::registry::{Context, RunCommand};
use crate::shown_zone::server_zone;

#[derive(clap::Args)]
pub(crate) struct TokensList {}

impl RunCommand for TokensList {
    async fn run(self, context: &Context) -> anyhow::Result<ExitCode> {
        let store = context.store().await?;
        let zone = server_zone(&store).await?;
        let tokens = store.list_tokens().await?;
        write_tokens(&tokens, &zone, std::io::stdout().lock())?;
        Ok(ExitCode::SUCCESS)
    }
}

fn write_tokens(
    tokens: &[TokenListing],
    zone: &ServerZone,
    mut out: impl Write,
) -> std::io::Result<()> {
    if tokens.is_empty() {
        return writeln!(out, "no tokens");
    }
    for token in tokens {
        let scopes: Vec<&str> = token
            .grant
            .scopes()
            .iter()
            .map(|scope| scope.as_str())
            .collect();
        let device = match (token.grant.device(), &token.device_name) {
            (Some(id), Some(name)) => format!("device {id} \"{name}\""),
            (Some(id), None) => format!("device {id}"),
            (None, _) => "no device".to_owned(),
        };
        let status = match token.status {
            TokenStatus::Active => "active".to_owned(),
            TokenStatus::Revoked { at } => format!("revoked {}", zone.stamp(at)),
        };
        writeln!(
            out,
            "{}  \"{}\"  scopes {}  {device}  created {}  {status}",
            token.id,
            token.label,
            scopes.join(", "),
            zone.stamp(token.created_at),
        )?;
    }
    Ok(())
}
