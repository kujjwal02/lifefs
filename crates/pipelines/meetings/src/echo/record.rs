//! The stored judgement of one merged transcript. The model's reply differs from run to run,
//! and a different reply changes the transcript's hash and so reruns the extraction. A rerun
//! over the same merge with the same judge reuses the stored judgement instead, after the
//! validator passes it again. The row keeps which lines were muted and which model muted them,
//! so a wrong mute can be found.

use lifefs_core::MeetingId;
use lifefs_store::{EchoJudgementKey, NewEchoJudgement, Store};
use sha2::{Digest as _, Sha256};

use super::{DuplicateMicSpan, EchoLine, propose, validate};
use crate::fault::StepFault;

/// What names one judgement: the meeting, the merge and the judge.
pub(super) struct JudgementKey {
    meeting: MeetingId,
    echo_lines_sha256: [u8; 32],
    judge_sha256: [u8; 32],
}

impl JudgementKey {
    /// The key of `lines`, the speech lines of the merged transcript as the judge reads them.
    /// Hashing what the judge reads, not the transcript, keeps a line's origin in the key.
    ///
    /// # Errors
    /// `NeedsCodeFix` when the lines do not serialize.
    pub(super) fn of(meeting: MeetingId, lines: &[EchoLine]) -> Result<Self, StepFault> {
        let lines_json = serde_json::to_vec(lines)
            .map_err(|error| StepFault::needs_code_fix(format!("echo lines json: {error}")))?;
        Ok(Self {
            meeting,
            echo_lines_sha256: Sha256::digest(&lines_json).into(),
            judge_sha256: propose::judge_sha256(),
        })
    }

    fn store_key(&self) -> EchoJudgementKey<'_> {
        EchoJudgementKey {
            meeting: self.meeting,
            echo_lines_sha256: &self.echo_lines_sha256,
            judge_sha256: &self.judge_sha256,
        }
    }
}

/// The stored mutes of the merge under `key`, when they pass the validator over `lines`. `None`
/// when the merge was never judged by this judge, or its stored mutes fail.
///
/// # Errors
/// A store fault.
pub(super) async fn stored(
    store: &Store,
    key: &JudgementKey,
    lines: &[EchoLine],
) -> Result<Option<Vec<DuplicateMicSpan>>, StepFault> {
    let spans = store
        .echo_judgement(&key.store_key())
        .await
        .map_err(|error| StepFault::store(&error))?;
    Ok(spans.and_then(|spans| valid(spans, lines)))
}

/// Records the validated mutes of the merge under `key` and returns the mutes to apply: the
/// first stored judgement under the key when it passes the validator, else `decisions`.
///
/// # Errors
/// A store fault, or `NeedsCodeFix` when the mutes do not serialize.
pub(super) async fn put(
    store: &Store,
    key: &JudgementKey,
    judged_by: JudgedBy<'_>,
    decisions: Vec<DuplicateMicSpan>,
    lines: &[EchoLine],
) -> Result<Vec<DuplicateMicSpan>, StepFault> {
    let muted_spans = serde_json::to_value(&decisions)
        .map_err(|error| StepFault::needs_code_fix(format!("echo judgement json: {error}")))?;
    let stored = store
        .put_echo_judgement(&NewEchoJudgement {
            key: key.store_key(),
            runner: judged_by.runner,
            model: judged_by.model,
            muted_spans,
        })
        .await
        .map_err(|error| StepFault::store(&error))?;
    Ok(valid(stored, lines).unwrap_or(decisions))
}

/// The runner kind and model that made a judgement.
pub(super) struct JudgedBy<'runner> {
    pub(super) runner: &'runner str,
    pub(super) model: &'runner str,
}

/// Stored mutes that read and pass the validator. A row in another shape, or one the merge's
/// lines refuse, is judged again rather than applied.
fn valid(spans: serde_json::Value, lines: &[EchoLine]) -> Option<Vec<DuplicateMicSpan>> {
    let decisions: Vec<DuplicateMicSpan> = serde_json::from_value(spans).ok()?;
    validate::validate(&decisions, lines).ok()?;
    Some(decisions)
}
