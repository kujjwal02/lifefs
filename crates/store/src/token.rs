//! API token text: `lfs_` plus 32 random bytes in base64url. The store keeps only the SHA-256 of
//! the 32 bytes. A slow hash adds nothing for a 256-bit secret.
//!
//! Minting is lifted from mrec `crates/rpc/src/tokens.rs` `generate`. mrec compared raw tokens
//! in constant time; here the store looks a token up by the hash of its secret, so the timing
//! of the lookup can reveal at most a hash prefix, which says nothing about a 256-bit secret.

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use sha2::{Digest as _, Sha256};

pub const TOKEN_PREFIX: &str = "lfs_";
const SECRET_BYTE_COUNT: usize = 32;

/// The SHA-256 of a token's secret bytes: what the store keeps and looks tokens up by.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct SecretHash([u8; 32]);

impl SecretHash {
    /// The hash of a presented `lfs_<base64url>` token, or `None` when the text is not one.
    #[must_use]
    pub fn of_token_text(text: &str) -> Option<Self> {
        let secret = URL_SAFE_NO_PAD
            .decode(text.strip_prefix(TOKEN_PREFIX)?)
            .ok()
            .filter(|bytes| bytes.len() == SECRET_BYTE_COUNT)?;
        Some(Self::of_secret(&secret))
    }

    #[must_use]
    pub const fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }

    fn of_secret(secret: &[u8]) -> Self {
        Self(Sha256::digest(secret).into())
    }
}

// Debug never shows the hash: it identifies a live credential.
impl std::fmt::Debug for SecretHash {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("SecretHash(..)")
    }
}

/// A new token: the text shown to the person once, and the hash the store keeps.
pub struct MintedToken {
    pub text: String,
    pub hash: SecretHash,
}

#[derive(Debug, thiserror::Error)]
#[error("could not read the operating system random source: {0}")]
pub struct MintError(getrandom::Error);

impl MintedToken {
    /// # Errors
    /// [`MintError`] when the operating system random source fails.
    pub fn mint() -> Result<Self, MintError> {
        let mut secret = [0; SECRET_BYTE_COUNT];
        getrandom::fill(&mut secret).map_err(MintError)?;
        Ok(Self {
            text: format!("{TOKEN_PREFIX}{}", URL_SAFE_NO_PAD.encode(secret)),
            hash: SecretHash::of_secret(&secret),
        })
    }
}
