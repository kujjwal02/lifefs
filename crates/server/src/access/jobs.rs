//! The job rows of the route table: the job list, one job's transitions, a retry, and the
//! pipeline sweep.

use lifefs_core::TokenScope;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum JobRoute {
    List,
    Transitions,
    Retry,
    /// Runs the sweep the timer runs, and reports what it did.
    Sweep,
}

impl JobRoute {
    pub(super) const fn method(self) -> &'static str {
        match self {
            Self::List | Self::Transitions => "GET",
            Self::Retry | Self::Sweep => "POST",
        }
    }

    pub(super) const fn template(self) -> &'static str {
        match self {
            Self::List => "/jobs",
            Self::Transitions => "/jobs/{job_id}/transitions",
            Self::Retry => "/jobs/{job_id}/retry",
            Self::Sweep => "/pipeline/sweep",
        }
    }

    pub(super) const fn accepts(self) -> &'static [TokenScope] {
        match self {
            Self::List | Self::Transitions => super::DEVICE_OR_READER,
            // A sweep pulls calendars and calls the title model: the owner's device and admin.
            Self::Retry | Self::Sweep => &[TokenScope::Device],
        }
    }
}
