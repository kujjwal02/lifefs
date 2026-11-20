//! Layer 2 echo judgements: the mic lines the echo pass muted in one merged transcript, kept so
//! a rerun over the same merge reuses them. The spans stay a JSON array here; the meetings
//! pipeline owns their shape.

use lifefs_core::MeetingId;

use crate::{Result, Store};

/// The key of one judgement: the merge it judged and what judged it.
#[derive(Debug, Clone, Copy)]
pub struct EchoJudgementKey<'key> {
    pub meeting: MeetingId,
    pub merged_transcript_sha256: &'key [u8; 32],
    /// SHA-256 of the prompt and the code that builds the request and checks the reply.
    pub judge_sha256: &'key [u8; 32],
}

/// One judgement to record.
#[derive(Debug, Clone)]
pub struct NewEchoJudgement<'key> {
    pub key: EchoJudgementKey<'key>,
    /// The `AgentRunner` kind, such as `claude-code`.
    pub runner: &'key str,
    pub model: &'key str,
    pub muted_spans: serde_json::Value,
}

impl Store {
    /// The muted spans of the judgement under `key`. `None` when the merge was not judged with
    /// this prompt.
    ///
    /// # Errors
    /// [`crate::Error::Database`].
    pub async fn echo_judgement(
        &self,
        key: &EchoJudgementKey<'_>,
    ) -> Result<Option<serde_json::Value>> {
        Ok(sqlx::query_scalar(
            "SELECT muted_spans FROM echo_judgements
             WHERE meeting_id = $1 AND merged_transcript_sha256 = $2 AND judge_sha256 = $3",
        )
        .bind(key.meeting.as_uuid())
        .bind(key.merged_transcript_sha256.as_slice())
        .bind(key.judge_sha256.as_slice())
        .fetch_optional(&self.pool)
        .await?)
    }

    /// Records a judgement and returns the muted spans stored under its key. The first
    /// judgement under a key stays: when two runs over one merge race, both take the first
    /// one's spans, so both write the same transcript.
    ///
    /// # Errors
    /// [`crate::Error::Database`].
    pub async fn put_echo_judgement(
        &self,
        new: &NewEchoJudgement<'_>,
    ) -> Result<serde_json::Value> {
        // The no-op update makes `RETURNING` give the stored row on a conflict.
        Ok(sqlx::query_scalar(
            "INSERT INTO echo_judgements
               (meeting_id, merged_transcript_sha256, judge_sha256, runner, model, muted_spans)
             VALUES ($1, $2, $3, $4, $5, $6)
             ON CONFLICT (meeting_id, merged_transcript_sha256, judge_sha256)
             DO UPDATE SET meeting_id = echo_judgements.meeting_id
             RETURNING muted_spans",
        )
        .bind(new.key.meeting.as_uuid())
        .bind(new.key.merged_transcript_sha256.as_slice())
        .bind(new.key.judge_sha256.as_slice())
        .bind(new.runner)
        .bind(new.model)
        .bind(&new.muted_spans)
        .fetch_one(&self.pool)
        .await?)
    }
}
