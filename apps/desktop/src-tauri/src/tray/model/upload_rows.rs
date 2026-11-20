//! The upload rows, shown only when they need the user, with Retry for rejected rows.

use super::{Feed, MenuEntry, TrayAction, action};
use crate::huddle::HuddleNotice;
use crate::outbox_drain::PauseCause;
use crate::uploads::{UploadsNow, UploadsStatus};

/// Upload rows, only when something needs the user: a paused or retrying drainer, refused rows,
/// a huddle secret file that cannot be read, a huddle lifefs does not record, or an outbox that
/// could not be read.
pub(super) fn upload_entries(uploads: &Feed<UploadsStatus>) -> Vec<MenuEntry> {
    let status = match uploads {
        Feed::Loading => return Vec::new(),
        Feed::Failed(failure) => return vec![MenuEntry::Status(failure.text().to_owned())],
        Feed::Read(status) => status,
    };
    let mut entries = Vec::new();
    match status.now {
        UploadsNow::Flowing => {}
        UploadsNow::Paused {
            cause,
            waiting_rows,
        } => entries.push(MenuEntry::Status(format!(
            "Uploads paused: {} · {}",
            pause_cause_text(cause),
            lines(waiting_rows, "waiting")
        ))),
        UploadsNow::Retrying { waiting_rows } => entries.push(MenuEntry::Status(format!(
            "Uploads retrying · {}",
            lines(waiting_rows, "waiting")
        ))),
    }
    match &status.huddle {
        HuddleNotice::Nothing => {}
        HuddleNotice::KeyUnreadable { path } => entries.push(MenuEntry::Status(format!(
            "Huddle capture is off: fix or remove {path}"
        ))),
        HuddleNotice::OutboxUnreadable => entries.push(MenuEntry::Status(
            "Huddle capture is off: the outbox file cannot be read".to_owned(),
        )),
        HuddleNotice::Declined => entries.push(MenuEntry::Status(
            "Huddle not recorded: Slack huddles was paused when it started".to_owned(),
        )),
    }
    match status.rejected_rows {
        0 => {}
        1 => entries.push(action(
            "Retry 1 rejected upload",
            TrayAction::RetryUploads,
            None,
        )),
        rows => entries.push(MenuEntry::Action {
            text: format!("Retry {rows} rejected uploads"),
            action: TrayAction::RetryUploads,
            accelerator: None,
        }),
    }
    entries
}

const fn pause_cause_text(cause: PauseCause) -> &'static str {
    match cause {
        PauseCause::NoToken => "no device token",
        PauseCause::TokenFileExposed => "others can read the token file",
        PauseCause::TokenRefused => "the server refused the token",
        PauseCause::NotLifefs => "the address is not a lifefs server",
    }
}

fn lines(rows: u32, state: &str) -> String {
    match rows {
        1 => format!("1 line {state}"),
        rows => format!("{rows} lines {state}"),
    }
}
