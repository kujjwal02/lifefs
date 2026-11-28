//! `lifefs tokens revoke <token-id>`: the token's next request gets 401.

use std::io::Write as _;
use std::process::ExitCode;

use lifefs_core::TokenId;
use lifefs_store::Revocation;

use crate::registry::{Context, RunCommand};
use crate::shown_zone::server_zone;

#[derive(clap::Args)]
pub(crate) struct TokensRevoke {
    /// The token id that `lifefs tokens list` and `lifefs tokens issue` print.
    token_id: TokenId,
}

impl RunCommand for TokensRevoke {
    async fn run(self, context: &Context) -> anyhow::Result<ExitCode> {
        let store = context.store().await?;
        let zone = server_zone(&store).await?;
        let revocation = store.revoke_token(self.token_id).await?;
        let mut out = std::io::stdout().lock();
        let token = self.token_id;
        match revocation {
            Revocation::Revoked { at } => {
                writeln!(out, "token {token} revoked {}", zone.stamp(at))?;
                Ok(ExitCode::SUCCESS)
            }
            Revocation::AlreadyRevoked { at } => {
                writeln!(out, "token {token} was already revoked {}", zone.stamp(at))?;
                Ok(ExitCode::SUCCESS)
            }
            Revocation::NotFound => {
                writeln!(std::io::stderr().lock(), "no token has id {token}")?;
                Ok(ExitCode::FAILURE)
            }
        }
    }
}
