//! Layer 2 caption verdicts: the caption check's answer for one sample of a meeting's captions,
//! kept so a rerun over the same sample reuses it. Each row names the revision and pipeline
//! version that judged it.

use lifefs_core::{CaptionVerdict, ClosedSet as _, InputRevision, MeetingId, PipelineVersion};
use sqlx::PgConnection;

use crate::call_audio::{TranscriptRerun, resubmit_latest};
use crate::{Result, Store};

/// The key of one verdict: the meeting and the question the model was asked.
#[derive(Debug, Clone, Copy)]
pub struct CaptionVerdictKey<'key> {
    pub meeting: MeetingId,
    /// SHA-256 of the prompt and the sampled caption lines.
    pub question_sha256: &'key [u8; 32],
}

/// One verdict to record.
#[derive(Debug, Clone)]
pub struct NewCaptionVerdict<'key> {
    pub key: CaptionVerdictKey<'key>,
    /// The `AgentRunner` kind, such as `claude-code`.
    pub runner: &'key str,
    pub model: &'key str,
    pub verdict: CaptionVerdict,
    /// The revision whose captions were sampled.
    pub revision: InputRevision,
    pub pipeline_version: &'key PipelineVersion,
}

/// What recording a verdict did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CaptionVerdictWrite {
    /// This write stored the verdict. `rerun` is what its transaction did to the transcript:
    /// `NotDue` for a verdict that changes no merge.
    Stored {
        verdict: CaptionVerdict,
        rerun: TranscriptRerun,
    },
    /// Another run stored a verdict under the key first. Its transaction queued any rerun the
    /// verdict needs.
    Raced(CaptionVerdict),
}

impl CaptionVerdictWrite {
    /// The verdict stored under the key.
    #[must_use]
    pub const fn verdict(self) -> CaptionVerdict {
        match self {
            Self::Stored { verdict, .. } | Self::Raced(verdict) => verdict,
        }
    }
}

impl Store {
    /// The verdict stored under `key`. `None` when this sample was never judged with this
    /// prompt.
    ///
    /// # Errors
    /// [`crate::Error::StoredVariant`] for a name this build does not know, or
    /// [`crate::Error::Database`].
    pub async fn caption_verdict(
        &self,
        key: &CaptionVerdictKey<'_>,
    ) -> Result<Option<CaptionVerdict>> {
        let mut connection = self.pool.acquire().await?;
        verdict_in(&mut connection, key).await
    }

    /// Records a verdict and, in the same transaction, queues `transcribe` on a new revision
    /// when the verdict changes the merge. A stored verdict therefore always has its rerun: a
    /// retry that finds the row needs to queue none. The first verdict under a key stays: when
    /// two runs over one sample race, both take the first one's verdict, so both merge the same
    /// transcript, and only the first queues a rerun.
    ///
    /// # Errors
    /// [`crate::Error::StoredVariant`] for a stored name this build does not know,
    /// [`crate::Error::Corrupt`] when the new revision queued no job, or
    /// [`crate::Error::Database`].
    pub async fn put_caption_verdict(
        &self,
        new: &NewCaptionVerdict<'_>,
    ) -> Result<CaptionVerdictWrite> {
        let mut transaction = self.pool.begin().await?;
        // The no-op update makes `RETURNING` give the stored row on a conflict. Postgres sets
        // `xmax` on the row that update locks and leaves it 0 on a row this statement inserted.
        let row = sqlx::query!(
            r#"INSERT INTO caption_verdicts
                 (meeting_id, question_sha256, runner, model, verdict, input_revision,
                  pipeline_version)
               VALUES ($1, $2, $3, $4, $5, $6, $7)
               ON CONFLICT (meeting_id, question_sha256)
               DO UPDATE SET meeting_id = caption_verdicts.meeting_id
               RETURNING verdict, (xmax = 0) AS "is_inserted!""#,
            new.key.meeting.as_uuid(),
            new.key.question_sha256.as_slice(),
            new.runner,
            new.model,
            new.verdict.as_str(),
            new.revision.as_i64(),
            new.pipeline_version.as_str(),
        )
        .fetch_one(&mut *transaction)
        .await?;
        let verdict: CaptionVerdict = row.verdict.parse()?;
        let write = if row.is_inserted {
            let rerun = if verdict.changes_merge() {
                resubmit_latest(&mut transaction, new.key.meeting).await?
            } else {
                TranscriptRerun::NotDue
            };
            CaptionVerdictWrite::Stored { verdict, rerun }
        } else {
            CaptionVerdictWrite::Raced(verdict)
        };
        transaction.commit().await?;
        Ok(write)
    }
}

async fn verdict_in(
    connection: &mut PgConnection,
    key: &CaptionVerdictKey<'_>,
) -> Result<Option<CaptionVerdict>> {
    let name = sqlx::query_scalar!(
        "SELECT verdict FROM caption_verdicts
         WHERE meeting_id = $1 AND question_sha256 = $2",
        key.meeting.as_uuid(),
        key.question_sha256.as_slice(),
    )
    .fetch_optional(&mut *connection)
    .await?;
    Ok(name.map(|name| name.parse()).transpose()?)
}
