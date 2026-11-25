//! A token issued into an owner-only file, for `lifefs tokens issue --write-to` and for a server
//! that issues the desktop app's tokens on its first start. Both go through here, so the file
//! and the stored hash always agree. The write order, file first and row second, is the reason
//! the store depends on `lifefs-device-token`: a crash between them leaves a file the store does
//! not know, which the next issue replaces, and never a live token with no file.

use std::collections::BTreeSet;

use lifefs_core::TokenScope;
use lifefs_device_token::DeviceTokenFile;

use crate::{IssuedToken, MintError, MintedToken, NewToken, Store};

#[derive(Debug, thiserror::Error)]
pub enum IssueToFileError {
    #[error(transparent)]
    Mint(#[from] MintError),
    #[error("could not create {path}; it must not exist yet: {source}")]
    Write {
        path: String,
        source: std::io::Error,
    },
    #[error("the token was not stored: {0}")]
    Store(crate::Error),
    #[error("the token was not stored ({store}); delete {path} by hand ({removal})")]
    StoreAndRemove {
        store: crate::Error,
        path: String,
        removal: std::io::Error,
    },
}

impl Store {
    /// Mints a token, writes its text to `file`, then stores its hash. The file is written and
    /// synced first, so a failed write stores no token. A failed store removes the file.
    ///
    /// # Errors
    /// [`IssueToFileError`] naming the step that failed.
    pub async fn issue_token_to_file(
        &self,
        scopes: BTreeSet<TokenScope>,
        label: String,
        file: &DeviceTokenFile,
    ) -> Result<IssuedToken, IssueToFileError> {
        let minted = MintedToken::mint()?;
        let path = file.path().display().to_string();
        file.create_new(&minted.text)
            .map_err(|source| IssueToFileError::Write {
                path: path.clone(),
                source,
            })?;
        let issued = self
            .issue_token(&NewToken {
                scopes,
                label,
                secret_hash: minted.hash,
            })
            .await;
        match issued {
            Ok(issued) => Ok(issued),
            // No token was stored for the file's text, so it must not stay.
            Err(store) => Err(match file.remove() {
                Ok(()) => IssueToFileError::Store(store),
                Err(removal) => IssueToFileError::StoreAndRemove {
                    store,
                    path,
                    removal,
                },
            }),
        }
    }
}
