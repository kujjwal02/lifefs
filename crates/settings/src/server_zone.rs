//! The server's `time_zone` setting as a checked zone (decision 127). The server names note files
//! and export files in it. The desktop caches it in its settings file (`CachedZone`), so the
//! menu and the Meet popup show times in it while the server is down, and the CLI shows times in
//! it. Until the desktop first reads the server's settings, the Mac shows UTC: a time labelled
//! UTC is true, where a guessed zone could be wrong.

use jiff::Timestamp;
use jiff::civil::DateTime;
use jiff::tz::{Offset, TimeZone};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::{DEFAULT_TIME_ZONE, SettingsError};

const UTC_NAME: &str = "UTC";

/// Asia/Kolkata has kept this offset since 1945.
const DEFAULT_ZONE_OFFSET_S: i32 = 19_800;

/// An IANA zone name that this build's zone database knows, checked once where it enters.
#[derive(Debug, Clone)]
pub struct ServerZone {
    name: String,
    zone: TimeZone,
}

impl ServerZone {
    /// The zone before the desktop has read the server's settings.
    #[must_use]
    pub fn utc() -> Self {
        Self {
            name: UTC_NAME.to_owned(),
            zone: TimeZone::UTC,
        }
    }

    /// `DEFAULT_TIME_ZONE`, the zone of a server whose `time_zone` is unset. A zone database
    /// without it gets the zone's fixed offset, which has not changed since 1945, so no time a
    /// note can hold is shown wrong and no caller has an error to handle.
    #[must_use]
    pub fn server_default() -> Self {
        let zone = TimeZone::get(DEFAULT_TIME_ZONE).unwrap_or_else(|_| {
            TimeZone::fixed(Offset::from_seconds(DEFAULT_ZONE_OFFSET_S).unwrap_or(Offset::UTC))
        });
        Self {
            name: DEFAULT_TIME_ZONE.to_owned(),
            zone,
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
    ///
    /// The label is decision 127's one wording: "UTC" at offset zero, else "UTC" and jiff's
    /// `%:z` ("UTC+05:30", "UTC-04:00", with ":SS" only for an offset with seconds). An
    /// abbreviation such as IST or BST comes from a zone database's names, which jiff and each
    /// browser's ICU write differently; the offset is the same number in every engine.
    #[must_use]
    pub fn shown(&self, at: Timestamp, format: &str) -> String {
        let zoned = at.to_zoned(self.zone.clone());
        if zoned.offset() == Offset::UTC {
            format!("{} {UTC_NAME}", zoned.strftime(format))
        } else {
            zoned
                .strftime(&format!("{format} {UTC_NAME}%:z"))
                .to_string()
        }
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

pub(crate) fn not_a_zone(name: &str) -> String {
    format!("{name:?} is not an IANA time zone this build knows, such as \"Europe/London\"")
}

// The name says which zone; two values with one name are one zone.
impl PartialEq for ServerZone {
    fn eq(&self, other: &Self) -> bool {
        self.name == other.name
    }
}

impl Eq for ServerZone {}

impl Serialize for ServerZone {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.name)
    }
}

impl<'de> Deserialize<'de> for ServerZone {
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
