//! The zone the Mac shows times in: the server's `time_zone_in_effect`, which the desktop caches
//! in its settings file so the menu and the Meet popup read it while the server is down
//! (decision 127). Until the desktop first reads the server's settings, the zone is UTC: a time
//! labelled UTC is true, where a guessed zone could be wrong.

use jiff::Timestamp;
use jiff::tz::TimeZone;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::SettingsError;

const UTC_NAME: &str = "UTC";

/// An IANA zone name that this build's zone database knows, checked once where it enters.
#[derive(Debug, Clone)]
pub struct ShownZone {
    name: String,
    zone: TimeZone,
}

impl ShownZone {
    /// The zone before the desktop has read the server's settings.
    #[must_use]
    pub fn utc() -> Self {
        Self {
            name: UTC_NAME.to_owned(),
            zone: TimeZone::UTC,
        }
    }

    /// Checks `name` against the zone database.
    ///
    /// # Errors
    ///
    /// `SettingsError::Invalid` naming `field` when `name` is not a zone the database knows.
    pub fn parse(field: &str, name: &str) -> Result<Self, SettingsError> {
        TimeZone::get(name)
            .map(|zone| Self {
                name: name.to_owned(),
                zone,
            })
            .map_err(|_| SettingsError::Invalid {
                field: field.to_owned(),
                reason: not_a_zone(name),
            })
    }

    /// The IANA name, as the server and the extension name the zone.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    /// "15:40 IST": the clock time at `at` and the zone's abbreviation then, which follows a
    /// clock change.
    #[must_use]
    pub fn clock(&self, at: Timestamp) -> String {
        at.to_zoned(self.zone.clone())
            .strftime("%H:%M %Z")
            .to_string()
    }
}

fn not_a_zone(name: &str) -> String {
    format!("{name:?} is not an IANA time zone such as \"Europe/London\"")
}

// The name says which zone; two values with one name are one zone.
impl PartialEq for ShownZone {
    fn eq(&self, other: &Self) -> bool {
        self.name == other.name
    }
}

impl Eq for ShownZone {}

impl Serialize for ShownZone {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.name)
    }
}

impl<'de> Deserialize<'de> for ShownZone {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let name = String::deserialize(deserializer)?;
        TimeZone::get(&name)
            .map(|zone| Self {
                zone,
                name: name.clone(),
            })
            .map_err(|_| serde::de::Error::custom(not_a_zone(&name)))
    }
}
