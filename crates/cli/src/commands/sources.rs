//! `lifefs sources`: every source kind with its stored connections and their state, times in IST.
//! `sources sign-in` and `sources pull` are its subcommands.

use std::collections::BTreeMap;
use std::io::Write;
use std::process::ExitCode;

use lifefs_core::{ClosedSet as _, SourceConnection, SourceKind, VariantArray as _};
use lifefs_source_sdk::{ConnectionKey, SourceRepository as _, StoredConnection};

use crate::commands::{sources_pull, sources_sign_in};
use crate::ist::ist_time;
use crate::registry::{Context, RunCommand};

#[derive(clap::Args)]
#[command(args_conflicts_with_subcommands = true)]
pub(crate) struct Sources {
    #[command(subcommand)]
    action: Option<SourcesAction>,
}

#[derive(clap::Subcommand)]
enum SourcesAction {
    /// Sign an account in through the browser and store its refresh token.
    SignIn(sources_sign_in::SourcesSignIn),
    /// Pull each signed-in account once and store what changed.
    Pull(sources_pull::SourcesPull),
}

impl RunCommand for Sources {
    async fn run(self, context: &Context) -> anyhow::Result<ExitCode> {
        match self.action {
            Some(SourcesAction::SignIn(command)) => command.run(context).await,
            Some(SourcesAction::Pull(command)) => command.run(context).await,
            None => {
                let connections = context.store().await?.connections().await?;
                write_sources(&connections, std::io::stdout().lock())?;
                Ok(ExitCode::SUCCESS)
            }
        }
    }
}

fn write_sources(
    connections: &[(ConnectionKey, StoredConnection)],
    mut out: impl Write,
) -> std::io::Result<()> {
    let mut by_kind: BTreeMap<SourceKind, Vec<&(ConnectionKey, StoredConnection)>> =
        BTreeMap::new();
    for connection in connections {
        by_kind
            .entry(connection.0.kind)
            .or_default()
            .push(connection);
    }
    for kind in SourceKind::VARIANTS {
        let rows = by_kind.get(kind).map_or(&[][..], Vec::as_slice);
        if rows.is_empty() {
            writeln!(out, "{}  no connection recorded", kind.as_str())?;
        }
        for (key, connection) in rows {
            let account = if key.account.is_empty() {
                String::new()
            } else {
                format!("  {}", key.account)
            };
            let last_pull = connection.last_success_at.map_or_else(
                || "never pulled".to_owned(),
                |at| format!("last pull {}", ist_time(at)),
            );
            writeln!(
                out,
                "{}{account}  {}  {last_pull}",
                kind.as_str(),
                state_text(connection.state),
            )?;
        }
    }
    Ok(())
}

fn state_text(state: SourceConnection) -> String {
    match state {
        SourceConnection::NeedsAuth { problem, since } => format!(
            "needs sign-in ({problem}) since {}: run `lifefs sources sign-in`",
            ist_time(since)
        ),
        SourceConnection::Healthy { .. } => "healthy".to_owned(),
        SourceConnection::Degraded {
            fault,
            failures,
            since,
        } => format!(
            "degraded since {} ({failures} failed pulls, last {fault})",
            ist_time(since)
        ),
        SourceConnection::Paused { since } => format!("paused since {}", ist_time(since)),
    }
}
