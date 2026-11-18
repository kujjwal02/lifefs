//! A point in time typed by a person: a span back from now, an IST wall time, or an RFC 3339
//! time with its offset.

use jiff::civil::DateTime;
use jiff::{SignedDuration, Timestamp};

#[derive(Debug, Clone, Copy)]
pub(crate) enum When {
    /// This long before now.
    Ago(SignedDuration),
    At(Timestamp),
}

const FORMS: &str = "a span back from now (`90m`, `2h`), an IST time (`2026-11-18 16:00`), \
                     or an RFC 3339 time with its offset";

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
            let at = wall
                .to_zoned(telemetry::timeline::ist())
                .map_err(|error| format!("{text:?} is not a valid IST time: {error}"))?;
            return Ok(Self::At(at.timestamp()));
        }
        Err(format!("{text:?} is not a time; use {FORMS}"))
    }

    /// The UTC time this stands for, with `now` as the clock.
    pub(crate) fn resolve(self, now: Timestamp, flag: &str) -> anyhow::Result<Timestamp> {
        match self {
            Self::Ago(span) => now.checked_sub(span).map_err(|error| {
                anyhow::anyhow!("{flag} reaches before the earliest time: {error}")
            }),
            Self::At(at) => Ok(at),
        }
    }
}
