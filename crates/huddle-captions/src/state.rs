//! What the caller stores between runs so a restart resumes the same huddle. The reader keeps no
//! other state across a restart.

use hmac::{Hmac, KeyInit as _, Mac as _};
use jiff::Timestamp;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::line::HuddleLine;

/// A huddle's id: the UTC start time with milliseconds, such as `20261119T101500.123Z`. It holds no
/// channel name, since a channel name can name a client.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct HuddleId(String);

impl HuddleId {
    #[must_use]
    pub fn at(started_at: Timestamp) -> Self {
        Self(started_at.strftime("%Y%m%dT%H%M%S%.3fZ").to_string())
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The observation's `external_id`: `<huddle id>:<seq>`.
    #[must_use]
    pub fn external_id(&self, seq: u64) -> String {
        format!("{}:{seq}", self.0)
    }
}

/// Where the reader stopped in one huddle. The reader reports a new value after each batch the
/// outbox accepted. The caller stores it and passes it to `spawn` after a restart.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReaderState {
    pub huddle_id: HuddleId,
    /// `channel_key` of the huddle's channel. A restart resumes only a huddle whose window title
    /// names the same channel. It holds no name, since the cursor goes to the server while
    /// capture may be paused (decision 54).
    pub channel_key: String,
    /// The seq of the last line the outbox accepted. The first line of a huddle has seq 1.
    pub last_seq: u64,
    /// Hash of the last line Slack can show again, without its time; a heartbeat never counts.
    /// Lines at or before it are not sent again.
    pub last_line_hash: String,
    /// When the reader last saw the huddle, so a stale state is not resumed.
    pub last_seen_at: Timestamp,
}

#[cfg(target_os = "macos")]
impl ReaderState {
    #[must_use]
    pub(crate) fn new(huddle_id: HuddleId, channel_key: String, seen_at: Timestamp) -> Self {
        Self {
            huddle_id,
            channel_key,
            last_seq: 0,
            last_line_hash: String::new(),
            last_seen_at: seen_at,
        }
    }
}

/// The hash of a line's content, without `seen_at`: the same row text read again hashes the same.
#[must_use]
pub fn line_hash(line: &HuddleLine) -> String {
    let mut content = serde_json::to_value(line).unwrap_or(serde_json::Value::Null);
    if let Some(fields) = content.as_object_mut() {
        fields.remove("seen_at");
    }
    let digest = Sha256::digest(content.to_string().as_bytes());
    let prefix = digest
        .as_slice()
        .first_chunk::<8>()
        .copied()
        .unwrap_or_default();
    format!("{:016x}", u64::from_be_bytes(prefix))
}

/// The secret that keys `channel_key`: random bytes made once per install and kept on the Mac.
pub const CHANNEL_SECRET_LEN: usize = 32;

/// Makes the name-free key of a channel. The key is an HMAC-SHA256 under a secret that never
/// leaves the Mac, so the cursor on the server cannot be tested against a list of channel names
/// or DM members. The same Mac resumes a huddle by recomputing the key.
#[derive(Clone)]
pub struct ChannelKeys {
    mac: Hmac<Sha256>,
}

impl ChannelKeys {
    /// # Errors
    ///
    /// `BadChannelSecret` when `secret` is not `CHANNEL_SECRET_LEN` bytes.
    pub fn from_secret(secret: &[u8]) -> Result<Self, BadChannelSecret> {
        if secret.len() != CHANNEL_SECRET_LEN {
            return Err(BadChannelSecret {
                found_len: secret.len(),
            });
        }
        let mac = Hmac::<Sha256>::new_from_slice(secret).map_err(|_| BadChannelSecret {
            found_len: secret.len(),
        })?;
        Ok(Self { mac })
    }

    /// The key of `channel`: the tag as 64 hex digits.
    #[must_use]
    pub fn key_of(&self, channel: &str) -> String {
        let mut mac = self.mac.clone();
        mac.update(channel.as_bytes());
        mac.finalize()
            .into_bytes()
            .iter()
            .flat_map(|byte| [byte >> 4, byte & 0x0f])
            .filter_map(|nibble| char::from_digit(u32::from(nibble), 16))
            .collect()
    }
}

/// The channel secret has the wrong size: the file is damaged.
#[derive(Debug, thiserror::Error)]
#[error("the channel secret has {found_len} bytes; it needs {CHANNEL_SECRET_LEN}")]
pub struct BadChannelSecret {
    pub found_len: usize,
}

impl std::fmt::Debug for ChannelKeys {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("ChannelKeys(..)")
    }
}
