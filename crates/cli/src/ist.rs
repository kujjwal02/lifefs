//! Times shown to the user, in IST. Stored and queried times stay UTC.

use jiff::Timestamp;

/// `2026-11-18 16:07:03 IST`.
pub(crate) fn ist_time(at: Timestamp) -> String {
    at.to_zoned(telemetry::timeline::ist())
        .strftime("%Y-%m-%d %H:%M:%S IST")
        .to_string()
}
