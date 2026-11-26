//! The rows that need the user: uploads, with Retry for rejected rows, and Retry failed for
//! failed jobs.

use super::{Feed, MenuEntry, TrayAction, action, text};
use crate::huddle::HuddleNotice;
use crate::uploads::{UploadsNow, UploadsStatus};

/// Upload rows, only when something needs the user: a paused or retrying drainer, refused rows,
/// a huddle secret file that cannot be read, a huddle lifefs does not record, or an outbox that
/// could not be read.
pub(super) fn upload_entries(uploads: &Feed<UploadsStatus>) -> Vec<MenuEntry> {
    let status = match uploads {
        Feed::Loading => return Vec::new(),
        Feed::Failed(failure) => {
            return vec![MenuEntry::Status(text::read_failure(*failure).to_owned())];
        }
        Feed::Read(status) => status,
    };
    let mut entries = Vec::new();
    match status.now {
        UploadsNow::Flowing => {}
        UploadsNow::Paused {
            cause,
            waiting_rows,
        } => entries.push(MenuEntry::Status(text::uploads_paused(cause, waiting_rows))),
        UploadsNow::Retrying { waiting_rows } => {
            entries.push(MenuEntry::Status(text::uploads_retrying(waiting_rows)));
        }
    }
    match &status.huddle {
        HuddleNotice::Nothing => {}
        HuddleNotice::KeyUnreadable { path } => {
            entries.push(MenuEntry::Status(text::huddle_key_unreadable(path)));
        }
        HuddleNotice::OutboxUnreadable => {
            entries.push(MenuEntry::Status(text::HUDDLE_OUTBOX_UNREADABLE.to_owned()));
        }
        HuddleNotice::Declined => entries.push(MenuEntry::Status(text::HUDDLE_DECLINED.to_owned())),
    }
    match status.rejected_rows {
        0 => {}
        1 => entries.push(action(
            text::RETRY_ONE_UPLOAD,
            TrayAction::RetryUploads,
            None,
        )),
        rows => entries.push(MenuEntry::Action {
            text: text::retry_uploads(rows),
            action: TrayAction::RetryUploads,
            accelerator: None,
        }),
    }
    entries
}

/// Retry failed, so a failed job is retried in 2 clicks, without the inspector. `count` is the
/// server's last answer.
pub(super) fn retry_failed_entry(count: u32) -> Option<MenuEntry> {
    (count > 0).then(|| MenuEntry::Action {
        text: text::retry_failed(count),
        action: TrayAction::RetryFailedJobs,
        accelerator: None,
    })
}
