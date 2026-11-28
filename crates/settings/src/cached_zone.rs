//! The server's zone as one Mac's settings file caches it. A cache must not take the file down
//! with it: a macOS zone database update can drop or rename a zone the desktop cached, and a
//! refused zone then reads as UTC while every other key of the file still loads.

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::ServerZone;

/// What the settings file's `time_zone` holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CachedZone {
    /// A zone this build's zone database knows.
    Known(ServerZone),
    /// A name this build's zone database refuses. Times show in UTC until the desktop caches a
    /// zone it knows; the name stays in the file, so a later save does not drop what the server
    /// sent.
    Refused { name: String },
}

impl CachedZone {
    /// The zone every surface shows times in: the cached one, or UTC for a refused name.
    #[must_use]
    pub fn shown(&self) -> ServerZone {
        match self {
            Self::Known(zone) => zone.clone(),
            Self::Refused { .. } => ServerZone::utc(),
        }
    }
}

impl Serialize for CachedZone {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Known(zone) => zone.serialize(serializer),
            Self::Refused { name } => serializer.serialize_str(name),
        }
    }
}

impl<'de> Deserialize<'de> for CachedZone {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let name = String::deserialize(deserializer)?;
        Ok(ServerZone::parse("time_zone", &name).map_or(Self::Refused { name }, Self::Known))
    }
}
