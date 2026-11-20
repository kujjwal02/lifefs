//! Id newtypes. The store converts at its edge; nothing else sees a raw uuid or integer.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// An id text that is not a uuid. Names the field.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{field} is not a uuid: {reason}")]
pub struct InvalidId {
    pub field: &'static str,
    pub reason: String,
}

macro_rules! uuid_v7_id {
    ($(#[$doc:meta])* $name:ident, $field:literal) => {
        $(#[$doc])*
        #[derive(
            Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize,
            JsonSchema,
        )]
        #[serde(transparent)]
        pub struct $name(Uuid);

        impl $name {
            /// A new time-ordered id, as mrec mints them. It reads the clock and the OS random
            /// source, so call it in the shell, never inside a `step` function.
            #[must_use]
            pub fn mint() -> Self {
                Self(Uuid::now_v7())
            }

            #[must_use]
            pub const fn from_uuid(raw: Uuid) -> Self {
                Self(raw)
            }

            #[must_use]
            pub const fn as_uuid(self) -> Uuid {
                self.0
            }
        }

        impl ::core::fmt::Display for $name {
            fn fmt(&self, formatter: &mut ::core::fmt::Formatter<'_>) -> ::core::fmt::Result {
                self.0.fmt(formatter)
            }
        }

        impl ::core::str::FromStr for $name {
            type Err = InvalidId;

            fn from_str(text: &str) -> Result<Self, Self::Err> {
                Uuid::parse_str(text)
                    .map(Self)
                    .map_err(|error| InvalidId { field: $field, reason: error.to_string() })
            }
        }
    };
}

uuid_v7_id!(
    /// One meeting: a call and everything derived from it.
    MeetingId,
    "meeting_id"
);
uuid_v7_id!(
    /// One call: a Meet meeting across its rejoins, or one huddle. Its meeting's stream key.
    CallId,
    "call_id"
);
uuid_v7_id!(
    /// One immutable observation from one source.
    ObservationId,
    "observation_id"
);
uuid_v7_id!(
    /// One enrolled device, such as the Mac running the desktop app.
    DeviceId,
    "device_id"
);
uuid_v7_id!(
    /// One issued API token. The secret itself never leaves the store.
    TokenId,
    "token_id"
);
uuid_v7_id!(
    /// One Ask chat: its turn lifecycle and its steps.
    ChatId,
    "chat_id"
);

/// One job row: a (meeting, step) pair. A database sequence, as in mrec, so a person can type it
/// in `lifefs retry <job>`.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(transparent)]
pub struct JobId(i64);

impl JobId {
    #[must_use]
    pub const fn from_i64(raw: i64) -> Self {
        Self(raw)
    }

    #[must_use]
    pub const fn as_i64(self) -> i64 {
        self.0
    }
}

impl ::core::fmt::Display for JobId {
    fn fmt(&self, formatter: &mut ::core::fmt::Formatter<'_>) -> ::core::fmt::Result {
        self.0.fmt(formatter)
    }
}

/// Fences one lease. A worker that lost its lease holds a stale token, and every event it sends
/// is rejected. Random (v4), as mrec's lease token.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(transparent)]
pub struct LeaseToken(Uuid);

impl LeaseToken {
    /// A new random token. Reads the OS random source: call it in the shell.
    #[must_use]
    pub fn mint() -> Self {
        Self(Uuid::new_v4())
    }

    #[must_use]
    pub const fn from_uuid(raw: Uuid) -> Self {
        Self(raw)
    }

    #[must_use]
    pub const fn as_uuid(self) -> Uuid {
        self.0
    }
}

/// Counts the captures of one meeting's input. A new capture or a rewind raises it, and work on
/// an older revision is superseded. Starts at 1, as in meeting-capture.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(transparent)]
pub struct InputRevision(i64);

impl InputRevision {
    pub const FIRST: Self = Self(1);

    #[must_use]
    pub const fn from_i64(raw: i64) -> Self {
        Self(raw)
    }

    #[must_use]
    pub const fn as_i64(self) -> i64 {
        self.0
    }

    #[must_use]
    pub const fn next(self) -> Self {
        Self(self.0.saturating_add(1))
    }
}

/// A Google Drive file id, such as the id of a call's archive folder: letters, digits, `-` and
/// `_`. Drive gives a folder an id of the same form, so this type names folders too. An id of any
/// other form never names a Drive file, and a URL or query built from it could name another
/// file. The `call_media` table's CHECK holds the same rule.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, JsonSchema)]
#[serde(transparent)]
pub struct DriveFileId(String);

/// A text that is no Drive file id.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("drive file id {found:?} is not valid: use letters, digits, '-' and '_' only")]
pub struct DriveFileIdError {
    pub found: String,
}

impl DriveFileId {
    /// # Errors
    /// Returns [`DriveFileIdError`] for an empty id, or one with a character other than a
    /// letter, a digit, `-` or `_`.
    pub fn parse(raw: &str) -> Result<Self, DriveFileIdError> {
        let is_drive_id = !raw.is_empty()
            && raw
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'));
        if !is_drive_id {
            return Err(DriveFileIdError {
                found: raw.to_owned(),
            });
        }
        Ok(Self(raw.to_owned()))
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl ::core::fmt::Display for DriveFileId {
    fn fmt(&self, formatter: &mut ::core::fmt::Formatter<'_>) -> ::core::fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl<'de> Deserialize<'de> for DriveFileId {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        Self::parse(&text).map_err(serde::de::Error::custom)
    }
}
