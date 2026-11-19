//! What the caller stores between runs so a restart resumes the same huddle. The reader keeps no
//! other state across a restart.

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

/// A name-free key for a channel, to tell after a restart whether a window is the same huddle's.
/// A channel name or a DM's people never reach the server through it. The key is a hash, so
/// whoever holds a list of names can still test them against it.
#[must_use]
pub fn channel_key(channel: &str) -> String {
    let digest = Sha256::digest(channel.as_bytes());
    let prefix = digest
        .as_slice()
        .first_chunk::<8>()
        .copied()
        .unwrap_or_default();
    format!("{:016x}", u64::from_be_bytes(prefix))
}
