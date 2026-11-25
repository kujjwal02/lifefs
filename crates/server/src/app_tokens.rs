//! The desktop app's two tokens, for a server the app starts itself. The app has no CLI step,
//! so the server issues them into the config's `token_dir` after its migrations and before it
//! listens. A token file whose token the store does not know, such as one left beside a data
//! folder that was reset, is replaced. A file others can read is replaced too. Before a file gets
//! a new token, its token and every earlier app token of that scope are revoked, so a token that
//! may have leaked, or a copy of a lost file, stops working.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use lifefs_core::TokenScope;
use lifefs_device_token::{
    DEVICE_TOKEN_FILE_NAME, DeviceTokenFile, DeviceTokenProblem, MAIN_WINDOW_TOKEN_FILE_NAME,
};
use lifefs_store::{IssueToFileError, SecretHash, Store, TokenStatus};

/// The label of both tokens, and the name of the device the device token enrols.
const APP_TOKEN_LABEL: &str = "lifefs app";

#[derive(Debug, thiserror::Error)]
pub enum AppTokenError {
    #[error(transparent)]
    Issue(#[from] IssueToFileError),
    #[error("could not check or revoke a stored token: {0}")]
    Store(#[from] lifefs_store::Error),
    #[error("could not read the token file {path}; fix its permissions or remove it: {source}")]
    Unreadable {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("could not remove the unusable token file {path}: {source}")]
    Remove {
        path: PathBuf,
        source: std::io::Error,
    },
}

/// What one token file holds, as the server sees it.
enum TokenFileState {
    /// A token the store has, unrevoked, in an owner-only file.
    Known,
    /// No file, or a token the store does not know or that cannot be a token.
    Unusable,
    /// A token others can read. It is revoked before the file is replaced.
    Exposed { text: String },
}

/// Issues each app token whose file is missing, exposed, or holds a token the store does not
/// know.
///
/// # Errors
/// `AppTokenError` when a read, a lookup, a revocation, a removal or an issue fails.
pub(crate) async fn issue_missing(store: &Store, token_dir: &Path) -> Result<(), AppTokenError> {
    let wanted = [
        (DEVICE_TOKEN_FILE_NAME, TokenScope::Device),
        (MAIN_WINDOW_TOKEN_FILE_NAME, TokenScope::MainWindow),
    ];
    for (file_name, scope) in wanted {
        let file = DeviceTokenFile::at(token_dir.join(file_name));
        match state_of(store, &file).await? {
            TokenFileState::Known => continue,
            TokenFileState::Unusable => {}
            TokenFileState::Exposed { text } => revoke(store, &text).await?,
        }
        revoke_earlier(store, scope).await?;
        file.remove().map_err(|source| AppTokenError::Remove {
            path: file.path().to_path_buf(),
            source,
        })?;
        store
            .issue_token_to_file(BTreeSet::from([scope]), APP_TOKEN_LABEL.to_owned(), &file)
            .await?;
        tracing::info!("issued a desktop app token");
    }
    Ok(())
}

async fn state_of(store: &Store, file: &DeviceTokenFile) -> Result<TokenFileState, AppTokenError> {
    let unreadable = |source| AppTokenError::Unreadable {
        path: file.path().to_path_buf(),
        source,
    };
    match file.read() {
        Ok(token) => Ok(if is_active(store, token.reveal()).await? {
            TokenFileState::Known
        } else {
            TokenFileState::Unusable
        }),
        Err(DeviceTokenProblem::Missing | DeviceTokenProblem::Malformed) => {
            Ok(TokenFileState::Unusable)
        }
        Err(DeviceTokenProblem::Exposed) => {
            let text = std::fs::read_to_string(file.path()).map_err(unreadable)?;
            Ok(TokenFileState::Exposed {
                text: text.trim().to_owned(),
            })
        }
        // A read that fails now may work later: replacing the file would orphan a live token.
        Err(DeviceTokenProblem::Unreadable) => Err(unreadable(std::io::Error::other(
            "the file is there and could not be read",
        ))),
    }
}

async fn is_active(store: &Store, text: &str) -> Result<bool, AppTokenError> {
    let Some(hash) = SecretHash::of_token_text(text) else {
        return Ok(false);
    };
    Ok(store.active_token(&hash).await?.is_some())
}

/// Revokes every active app token of `scope`, before its file gets a new one. A copy of a lost
/// or replaced file, such as one in a backup, then stops working.
async fn revoke_earlier(store: &Store, scope: TokenScope) -> Result<(), AppTokenError> {
    let earlier = store.list_tokens().await?.into_iter().filter(|token| {
        token.label == APP_TOKEN_LABEL
            && token.status == TokenStatus::Active
            && token.grant.scopes().iter().eq([&scope])
    });
    for token in earlier {
        store.revoke_token(token.id).await?;
        tracing::info!("revoked an earlier desktop app token");
    }
    Ok(())
}

async fn revoke(store: &Store, text: &str) -> Result<(), AppTokenError> {
    let Some(hash) = SecretHash::of_token_text(text) else {
        return Ok(());
    };
    if let Some(active) = store.active_token(&hash).await? {
        store.revoke_token(active.id).await?;
        tracing::warn!(
            error.kind = "token.file_exposed",
            "revoked a desktop app token whose file others could read"
        );
    }
    Ok(())
}
