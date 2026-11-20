//! What happens to a call's media files after the call: the Drive archive and the purge of local
//! files (decision D2). The retention period is a desktop setting (decision 84): the desktop
//! sends it with each purge-due poll, and the server marks records due with it.

use schemars::JsonSchema;
use serde::{Deserialize, Deserializer, Serialize};

/// Call media retention. Every switch starts off, so a new install deletes nothing.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, default)]
pub struct MediaSettings {
    /// On: once the desktop's retention period has passed after a call, the server marks its
    /// media due for purge when Drive holds a verified copy, and the desktop then deletes the
    /// local files. Off: nothing is marked.
    pub purge_enabled: bool,
    /// Uploads finalized call media to Google Drive. Starts off: the upload sends call audio and
    /// video to Google, and that needs the owner's consent.
    pub archive_enabled: bool,
}

/// How many days a call's media stays on the Mac after the capture ends or after a restore,
/// from 1 to 3650. The default is 90.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, JsonSchema)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(transparent)]
pub struct MediaRetention(u16);

impl MediaRetention {
    pub const MIN_DAYS: u16 = 1;
    /// Ten years.
    pub const MAX_DAYS: u16 = 3650;
    pub const DEFAULT: Self = Self(90);

    /// # Errors
    /// [`MediaRetentionError`] for a number of days outside 1 to 3650.
    pub fn from_days(days: u32) -> Result<Self, MediaRetentionError> {
        u16::try_from(days)
            .ok()
            .filter(|days| (Self::MIN_DAYS..=Self::MAX_DAYS).contains(days))
            .map(Self)
            .ok_or(MediaRetentionError { found: days })
    }

    #[must_use]
    pub const fn days(self) -> u16 {
        self.0
    }
}

impl Default for MediaRetention {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// A retention outside the range. Names the field and the range.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error(
    "media_retention_days {found} is not valid: use a whole number of days from {} to {}",
    MediaRetention::MIN_DAYS,
    MediaRetention::MAX_DAYS
)]
pub struct MediaRetentionError {
    pub found: u32,
}

impl<'de> Deserialize<'de> for MediaRetention {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let days = u32::deserialize(deserializer)?;
        Self::from_days(days).map_err(serde::de::Error::custom)
    }
}
