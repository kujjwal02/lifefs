//! The words of the rows about this Mac's setup, the Google accounts and the Drive archive.

pub(in crate::tray::model) const EXTENSION_NEVER_SEEN: &str =
    "Chrome extension: not connected; install it";
pub(in crate::tray::model) const EXTENSION_SILENT: &str =
    "Chrome extension: not heard from for 35 min";
pub(in crate::tray::model) const EXTENSION_PROTOCOL_DIFFERS: &str =
    "Chrome extension: update it or lifefs, their versions differ";
pub(in crate::tray::model) const MICROPHONE_REFUSED: &str =
    "Microphone access is off: calls record without your voice";
pub(in crate::tray::model) const SYSTEM_AUDIO_REFUSED: &str =
    "System Audio Recording access is off: calls record without the other people";
pub(in crate::tray::model) const HUDDLE_ACCESSIBILITY_REFUSED: &str =
    "Accessibility access is off: huddle captions are not read";
pub(in crate::tray::model) const MEET_ACCESSIBILITY_REFUSED: &str =
    "Accessibility access is off: Meet tab video needs a click";
pub(in crate::tray::model) const SOURCE_SIGN_IN_AGAIN: &str = " (Sign in again)";

pub(in crate::tray::model) fn calendar_account(email: &str) -> String {
    format!("Google Calendar: {email}")
}

pub(in crate::tray::model) fn drive_sign_in_again(keeper: &str) -> String {
    format!("Drive: sign in again ({keeper})")
}

pub(in crate::tray::model) fn drive_on(keeper: &str) -> String {
    format!("Drive: calls go to {keeper}")
}

/// The archive sweep retries a call whose archive step failed once an hour.
pub(in crate::tray::model) fn drive_not_archived(calls: u32) -> String {
    match calls {
        1 => "Drive: 1 call not archived, retried each hour".to_owned(),
        calls => format!("Drive: {calls} calls not archived, retried each hour"),
    }
}

pub(in crate::tray::model) fn drive_uploading(archived: u32) -> String {
    format!("Drive: {}, uploading", archived_calls(archived))
}

pub(in crate::tray::model) fn drive_archived(archived: u32) -> String {
    format!("Drive: {}", archived_calls(archived))
}

fn archived_calls(count: u32) -> String {
    match count {
        0 => "no call archived yet".to_owned(),
        1 => "1 call archived".to_owned(),
        count => format!("{count} calls archived"),
    }
}
