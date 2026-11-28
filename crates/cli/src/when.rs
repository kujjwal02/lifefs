//! A point in time typed by a person: a span back from now, a wall time in the server zone, or an
//! RFC 3339 time with its offset.

use jiff::civil::DateTime;
use jiff::{SignedDuration, Timestamp};
use lifefs_settings::ServerZone;

#[derive(Debug, Clone, Copy)]
pub(crate) enum When {
    /// This long before now.
    Ago(SignedDuration),
    At(Timestamp),
    /// A wall time with no offset. It names an instant once the server zone is known, which clap
    /// parses before.
    Wall(DateTime),
}

const FORMS: &str = "a span back from now (`90m`, `2h`), a time in the server zone \
                     (`2026-11-18 16:00`), or an RFC 3339 time with its offset";

impl When {
    pub(crate) fn parse(text: &str) -> Result<Self, String> {
        if let Ok(span) = text.parse::<SignedDuration>() {
            if span.is_negative() {
                return Err(format!("{text:?} is a negative span; use {FORMS}"));
            }
            return Ok(Self::Ago(span));
        }
        if let Ok(at) = text.parse::<Timestamp>() {
            return Ok(Self::At(at));
        }
        if let Ok(wall) = text.parse::<DateTime>() {
            return Ok(Self::Wall(wall));
        }
        Err(format!("{text:?} is not a time; use {FORMS}"))
    }

    /// The UTC time this stands for, with `now` as the clock and `zone` for a wall time.
    pub(crate) fn resolve(
        self,
        now: Timestamp,
        zone: &ServerZone,
        flag: &str,
    ) -> anyhow::Result<Timestamp> {
        match self {
            Self::Ago(span) => now.checked_sub(span).map_err(|error| {
                anyhow::anyhow!("{flag} reaches before the earliest time: {error}")
            }),
            Self::At(at) => Ok(at),
            Self::Wall(wall) => zone.instant_of(wall).map_err(|error| {
                anyhow::anyhow!("{flag} {wall} is not a time in {}: {error}", zone.name())
            }),
        }
    }
}
