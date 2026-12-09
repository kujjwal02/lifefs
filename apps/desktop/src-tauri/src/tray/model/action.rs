//! What a click on a menu row does, and the menu item id that names it.

use lifefs_core::SourceKind;

use crate::call_stop::{ResumePress, StopPress};
use crate::main_view_ids::MeetingId;
use crate::windows::SettingsPlace;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SwitchTo {
    Pause,
    Resume,
}

/// What a click on a menu row does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TrayAction {
    StopCall(StopPress),
    /// Records again a call this menu stopped, while its source still holds the session.
    ResumeCall(ResumePress),
    Reconnect,
    RetryUploads,
    RetryFailedJobs,
    /// Retries one failed job, from its meeting's submenu.
    RetryJob {
        job_id: i64,
    },
    /// Reprocesses a note whose render the owner's edits refused, discarding the edits, after a
    /// confirm. The title names the note in the confirm.
    OverwriteEdits {
        meeting_id: MeetingId,
        meeting_title: String,
    },
    OpenMain,
    OpenMeeting(MeetingId),
    OpenNotesFolder,
    SwitchSource {
        source: SourceKind,
        to: SwitchTo,
    },
    /// Settings, scrolled to the row that holds the fix.
    OpenSettingsAt(SettingsPlace),
    SwitchAll(SwitchTo),
    OpenSettings,
    OpenInspector,
    /// Shows the desktop's newest daily log file in Finder.
    ShowLogFile,
    CheckForUpdates,
    InstallUpdate,
    Quit,
}

impl TrayAction {
    /// The menu item id. It names the action, not the row's place, so a click on a menu built
    /// before a rebuild still finds the same action.
    #[must_use]
    pub fn menu_id(&self) -> String {
        match self {
            Self::StopCall(press) => format!("stop:{}", press.key.menu_name(press.source)),
            Self::ResumeCall(press) => {
                format!("resume:{}", press.stop.key.menu_name(press.stop.source))
            }
            Self::Reconnect => "reconnect".to_owned(),
            Self::RetryUploads => "retry-uploads".to_owned(),
            Self::RetryFailedJobs => "retry-failed-jobs".to_owned(),
            Self::RetryJob { job_id } => format!("retry-job:{job_id}"),
            Self::OverwriteEdits { meeting_id, .. } => {
                format!("overwrite-edits:{}", meeting_id.as_str())
            }
            Self::OpenMain => "main".to_owned(),
            Self::OpenMeeting(meeting_id) => format!("meeting:{}", meeting_id.as_str()),
            Self::OpenNotesFolder => "notes-folder".to_owned(),
            Self::SwitchSource { source, to } => {
                let verb = match to {
                    SwitchTo::Pause => "pause",
                    SwitchTo::Resume => "resume",
                };
                format!("source:{verb}:{source}")
            }
            Self::OpenSettingsAt(place) => format!("settings-{}", place.menu_name()),
            Self::SwitchAll(SwitchTo::Pause) => "pause-all".to_owned(),
            Self::SwitchAll(SwitchTo::Resume) => "resume-all".to_owned(),
            Self::OpenSettings => "settings".to_owned(),
            Self::OpenInspector => "inspector".to_owned(),
            Self::ShowLogFile => "show-log-file".to_owned(),
            Self::CheckForUpdates => "check-for-updates".to_owned(),
            Self::InstallUpdate => "install-update".to_owned(),
            Self::Quit => "quit".to_owned(),
        }
    }
}
