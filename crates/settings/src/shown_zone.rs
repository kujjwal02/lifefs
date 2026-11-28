//! The zone the Mac shows times in: the server's `time_zone_in_effect`, which the desktop caches
//! in its settings file so the menu and the Meet popup read it while the server is down
//! (decision 127). Until the desktop first reads the server's settings, the zone is UTC: a time
//! labelled UTC is true, where a guessed zone could be wrong.

use jiff::Timestamp;
use jiff::civil::DateTime;
use jiff::tz::{Offset, TimeZone};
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

    /// "15:40 UTC+05:30": the clock time at `at` and its zone label.
    #[must_use]
    pub fn clock(&self, at: Timestamp) -> String {
        self.shown(at, "%H:%M")
    }

    /// "2026-11-18 16:07:03 UTC+05:30": the date and time at `at` and its zone label.
    #[must_use]
    pub fn stamp(&self, at: Timestamp) -> String {
        self.shown(at, "%Y-%m-%d %H:%M:%S")
    }

    /// `at` written with the jiff `strftime` `format`, then a space and the zone label.
    #[must_use]
    pub fn shown(&self, at: Timestamp, format: &str) -> String {
        let zoned = at.to_zoned(self.zone.clone());
        format!(
            "{} {}",
            zoned.strftime(format),
            offset_label(zoned.offset())
        )
    }

    /// The wall time `wall` names in this zone. A time a clock change skips moves forward and a
    /// time it repeats takes the earlier instant, as jiff's default disambiguation does.
    ///
    /// # Errors
    ///
    /// The jiff error when `wall` is out of jiff's range.
    pub fn instant_of(&self, wall: DateTime) -> Result<Timestamp, jiff::Error> {
        wall.to_zoned(self.zone.clone())
            .map(|zoned| zoned.timestamp())
    }

    /// The zone itself, for code that does date arithmetic in it.
    #[must_use]
    pub fn zone(&self) -> &TimeZone {
        &self.zone
    }
}

/// The one zone label every surface shows (decision 127): "UTC" at offset zero, else
/// "UTC+05:30" or "UTC-04:00", with ":SS" only for an offset with seconds. An abbreviation such
/// as IST or BST comes from a zone database's names, which jiff and each browser's ICU write
/// differently; the offset is the same number in every engine and changes with daylight saving.
fn offset_label(offset: Offset) -> String {
    let total_s = offset.seconds();
    if total_s == 0 {
        return UTC_NAME.to_owned();
    }
    let sign = if total_s < 0 { '-' } else { '+' };
    let abs_s = total_s.unsigned_abs();
    let (hours, minutes, seconds) = (abs_s / 3600, abs_s / 60 % 60, abs_s % 60);
    if seconds == 0 {
        format!("UTC{sign}{hours:02}:{minutes:02}")
    } else {
        format!("UTC{sign}{hours:02}:{minutes:02}:{seconds:02}")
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
