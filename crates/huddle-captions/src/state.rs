//! What the caller stores between runs so a restart resumes the same huddle. The reader keeps no
//! other state across a restart.

use hmac::{Hmac, KeyInit as _, Mac as _};
use jiff::Timestamp;
use lifefs_core::{CallAdmission, SourcePause};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::line::HuddleLine;

/// Text that is not a huddle id: a UTC start time such as `20261119T101500.123Z`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("huddle_id is not a huddle start time such as 20261119T101500.123Z")]
pub struct InvalidHuddleId;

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

    /// The id of a huddle another part of the app names, such as a call's session id.
    ///
    /// # Errors
    ///
    /// `InvalidHuddleId` for text `at` did not write.
    pub fn parse(text: &str) -> Result<Self, InvalidHuddleId> {
        let id = Self(text.to_owned());
        id.started_at().map_err(|_| InvalidHuddleId)?;
        Ok(id)
    }

    fn started_at(&self) -> Result<Timestamp, jiff::Error> {
        jiff::fmt::strtime::parse("%Y%m%dT%H%M%S%.fZ", &self.0)
            .and_then(|parsed| parsed.to_datetime())
            .and_then(|datetime| datetime.to_zoned(jiff::tz::TimeZone::UTC))
            .map(|zoned| zoned.timestamp())
    }

    /// Whether lifefs records the huddle, judged by the start the id holds (decision 72). The
    /// reader judges a new huddle and a resumed one by the same time, so a restart gives the same
    /// answer. An id `at` did not write reads as declined.
    #[must_use]
    pub fn admission(&self, pause: &SourcePause) -> CallAdmission {
        match self.started_at() {
            Ok(started_at) => pause.admits(started_at),
            Err(_) => CallAdmission::Decline,
        }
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

    /// The seq of an `external_id` that `external_id` wrote for this huddle, or `None` for
    /// another huddle's id or any other text.
    #[must_use]
    pub fn seq_of(&self, external_id: &str) -> Option<u64> {
        external_id
            .strip_prefix(self.0.as_str())?
            .strip_prefix(':')?
            .parse()
            .ok()
    }
}

/// Where the reader stopped in one huddle. The reader reports a new value after each batch the
/// outbox accepted. The caller stores it and passes it to `spawn` after a restart.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReaderState {
    pub huddle_id: HuddleId,
    /// `channel_key` of the huddle's channel. A restart resumes only a huddle whose window title
    /// names the same channel. It holds no name, since the cursor goes to the server, and a
    /// declined huddle's cursor must not name its channel either.
    pub channel_key: String,
    /// The seq of the last line the outbox accepted when the cursor was stored. The first line of
    /// a huddle has seq 1. A resume continues after the outbox's own highest seq, since the
    /// cursor is stored a few seconds behind the outbox.
    pub last_seq: u64,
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
            last_seen_at: seen_at,
        }
    }
}

/// The hash of a line Slack shows again after a restart, so a resumed run can tell it was sent:
/// a row's id and text, an overlay line's speaker and text, a tile. Read flags such as `backlog`
/// and `seen_at` are left out, because a resumed run reads the same row with other flags. `None`
/// for a line the run makes itself, which Slack never shows again.
#[must_use]
pub fn line_hash(line: &HuddleLine) -> Option<String> {
    let identity = match line {
        HuddleLine::Row { row, text, .. } => serde_json::json!(["row", row, text]),
        HuddleLine::Overlay { speaker, text, .. } => serde_json::json!(["overlay", speaker, text]),
        HuddleLine::Tile {
            slack_user_id,
            name,
            is_self,
            ..
        } => serde_json::json!(["tile", slack_user_id, name, is_self]),
        HuddleLine::TileGone { slack_user_id, .. } => {
            serde_json::json!(["tile_gone", slack_user_id])
        }
        HuddleLine::Started { .. }
        | HuddleLine::Health { .. }
        | HuddleLine::Language { .. }
        | HuddleLine::LayoutProfile { .. }
        | HuddleLine::CaptionsTabPressed { .. }
        | HuddleLine::RecordingStopped { .. }
        | HuddleLine::RecordingResumed { .. }
        | HuddleLine::Heartbeat { .. }
        | HuddleLine::Ended { .. } => return None,
    };
    let digest = Sha256::digest(identity.to_string().as_bytes());
    let prefix = digest
        .as_slice()
        .first_chunk::<8>()
        .copied()
        .unwrap_or_default();
    Some(format!("{:016x}", u64::from_be_bytes(prefix)))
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
