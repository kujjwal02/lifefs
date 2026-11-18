//! Every legal move of a [`Job`](super::Job). [`step`](super::step) rejects a move missing from
//! this table, and the dev inspector and docs draw the state diagram from it.

use super::{JobEventKind as E, JobState as S};

/// One legal move: in state `from`, event `event` may lead to state `to`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct JobTransitionRule {
    pub from: S,
    pub event: E,
    pub to: S,
}

const fn rule(from: S, event: E, to: S) -> JobTransitionRule {
    JobTransitionRule { from, event, to }
}

pub const JOB_TRANSITIONS: &[JobTransitionRule] = &[
    rule(S::Queued, E::LeaseTaken, S::Leased),
    rule(S::Leased, E::LeaseRenewed, S::Leased),
    // A killed worker's job runs again under a new lease.
    rule(S::Leased, E::LeaseExpired, S::Queued),
    // A job that kills its worker again and again is a bug.
    rule(S::Leased, E::LeaseExpired, S::Failed),
    rule(S::Leased, E::StepSucceeded, S::Succeeded),
    rule(S::Leased, E::StepFailed, S::WaitingRetry),
    rule(S::Leased, E::StepFailed, S::Failed),
    rule(S::WaitingRetry, E::RetryDue, S::Queued),
    // A newer input supersedes any work on the older one, a running lease included. `Cancelled`
    // has no move here: a person stopped the job, and a new capture must not restart it.
    rule(S::Queued, E::InputRevised, S::Queued),
    rule(S::Leased, E::InputRevised, S::Queued),
    rule(S::WaitingRetry, E::InputRevised, S::Queued),
    rule(S::Succeeded, E::InputRevised, S::Queued),
    rule(S::Failed, E::InputRevised, S::Queued),
    rule(S::Failed, E::ManualRetry, S::Queued),
    rule(S::Failed, E::UserActed, S::Queued),
    rule(S::Failed, E::PipelineDeployed, S::Queued),
    rule(S::Queued, E::CancelRequested, S::Cancelled),
    rule(S::Leased, E::CancelRequested, S::Cancelled),
    rule(S::WaitingRetry, E::CancelRequested, S::Cancelled),
    rule(S::Failed, E::CancelRequested, S::Cancelled),
];

/// Whether the table holds the move.
pub(super) fn is_legal(from: S, event: E, to: S) -> bool {
    JOB_TRANSITIONS
        .iter()
        .any(|candidate| *candidate == rule(from, event, to))
}
