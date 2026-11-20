//! The name of a call folder: `<call_key>-<UTC start as YYYYMMDDTHHMMSSZ>`. One key names every
//! call of a recurring meeting, so the start time tells their folders apart.

use jiff::Timestamp;
use lifefs_core::CallKey;

const START_FORMAT: &str = "%Y%m%dT%H%M%SZ";

/// The folder name of a call that started at `started_at`.
#[must_use]
pub fn call_folder_name(call_key: &CallKey, started_at: Timestamp) -> String {
    format!("{call_key}-{}", started_at.strftime(START_FORMAT))
}

/// The call key of a call folder name, or `None` for a name of another form. A call key may hold
/// `-`, so the split is at the last one.
#[must_use]
pub fn call_key_of_folder(folder_name: &str) -> Option<CallKey> {
    let (call_key, started_at) = folder_name.rsplit_once('-')?;
    jiff::fmt::strtime::parse(START_FORMAT, started_at).ok()?;
    CallKey::parse(call_key).ok()
}

/// The UTC start time of a call folder name, or `None` for a name of another form.
#[must_use]
pub fn call_start_of_folder(folder_name: &str) -> Option<Timestamp> {
    let (_, started_at) = folder_name.rsplit_once('-')?;
    // The literal `Z` in the format sets no offset, so the civil time is read as UTC here.
    let civil = jiff::fmt::strtime::parse(START_FORMAT, started_at)
        .ok()?
        .to_datetime()
        .ok()?;
    jiff::tz::Offset::UTC.to_timestamp(civil).ok()
}
