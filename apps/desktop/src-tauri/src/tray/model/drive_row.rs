//! The Drive archive row while the Drive copy is on: how many calls Drive holds, an upload under
//! way, or what stops the archive (meeting-capture `crates/app/src/tray.rs:660-671` at 9ea7e3a).
//! The server holds the Drive copy choice and the keeper's grant; this Mac's job queue holds
//! each call's archive step.

use lifefs_desktop_jobs::{ArchiveRun, DesktopJob, JobFailure, JobStep, ListedState, Unfinished};

use super::{MenuEntry, TrayAction, text};
use crate::windows::{SettingsPlace, SettingsRow};

/// The Drive copy as the server reports it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DriveCopy {
    Off,
    On { keeper: String, grant: KeeperGrant },
}

/// Whether the keeper's grant can write to Drive.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeeperGrant {
    Usable,
    NeedsSignIn,
}

/// The archive steps of this Mac's call jobs, counted.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ArchiveTally {
    archived: u32,
    uploading: u32,
    /// Jobs whose archive step alone failed; the archive sweep runs them again each hour.
    not_archived: u32,
    /// Jobs that wait for the owner to give Drive access.
    awaiting_access: u32,
}

impl ArchiveTally {
    /// The tally of `jobs`. A job the build cannot read counts nowhere.
    #[must_use]
    pub fn of(jobs: impl IntoIterator<Item = ListedState>) -> Self {
        let mut tally = Self::default();
        for job in jobs {
            let count = match job {
                ListedState::Readable(DesktopJob::Done {
                    archive: ArchiveRun::Ran,
                    ..
                }) => &mut tally.archived,
                ListedState::Readable(DesktopJob::Running {
                    step: JobStep::Archive,
                    ..
                }) => &mut tally.uploading,
                ListedState::Readable(DesktopJob::Failed {
                    failure: JobFailure::DriveNeedsConsent,
                    ..
                }) => &mut tally.awaiting_access,
                ListedState::Readable(DesktopJob::Failed {
                    unfinished: Unfinished::ArchiveOnly,
                    ..
                }) => &mut tally.not_archived,
                ListedState::Readable(
                    DesktopJob::Done { .. }
                    | DesktopJob::Running { .. }
                    | DesktopJob::Failed { .. }
                    | DesktopJob::Queued { .. }
                    | DesktopJob::WaitingRetry { .. }
                    | DesktopJob::AwaitingOwner { .. },
                )
                | ListedState::Unreadable => continue,
            };
            *count = count.saturating_add(1);
        }
        tally
    }
}

/// The Drive row as the menu shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DriveRow {
    /// The copy is off, or the server has not answered: no row.
    Hidden,
    /// The copy is on, and the job queue did not read.
    On {
        keeper: String,
    },
    SignInAgain {
        keeper: String,
    },
    NotArchived {
        calls: u32,
    },
    Uploading {
        archived: u32,
    },
    Archived {
        archived: u32,
    },
}

impl DriveRow {
    /// The row for `copy` and this Mac's `jobs`, `None` when the queue did not read. What the
    /// owner must fix comes first.
    #[must_use]
    pub fn of(copy: &DriveCopy, jobs: Option<ArchiveTally>) -> Self {
        let keeper = match copy {
            DriveCopy::Off => return Self::Hidden,
            DriveCopy::On {
                keeper,
                grant: KeeperGrant::NeedsSignIn,
            } => {
                return Self::SignInAgain {
                    keeper: keeper.clone(),
                };
            }
            DriveCopy::On {
                keeper,
                grant: KeeperGrant::Usable,
            } => keeper,
        };
        let Some(tally) = jobs else {
            return Self::On {
                keeper: keeper.clone(),
            };
        };
        if tally.awaiting_access > 0 {
            return Self::SignInAgain {
                keeper: keeper.clone(),
            };
        }
        if tally.not_archived > 0 {
            return Self::NotArchived {
                calls: tally.not_archived,
            };
        }
        if tally.uploading > 0 {
            return Self::Uploading {
                archived: tally.archived,
            };
        }
        Self::Archived {
            archived: tally.archived,
        }
    }
}

/// The row. A sign-in opens the Google row of Settings, where the owner signs in again.
pub(super) fn drive_entry(row: &DriveRow) -> Option<MenuEntry> {
    let words = match row {
        DriveRow::Hidden => return None,
        DriveRow::SignInAgain { keeper } => {
            return Some(MenuEntry::Action {
                text: text::drive_sign_in_again(keeper),
                action: TrayAction::OpenSettingsAt(SettingsPlace::Row(SettingsRow::Google)),
                accelerator: None,
            });
        }
        DriveRow::On { keeper } => text::drive_on(keeper),
        DriveRow::NotArchived { calls } => text::drive_not_archived(*calls),
        DriveRow::Uploading { archived } => text::drive_uploading(*archived),
        DriveRow::Archived { archived } => text::drive_archived(*archived),
    };
    Some(MenuEntry::Status(words))
}
