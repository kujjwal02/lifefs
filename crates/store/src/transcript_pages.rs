//! Pages of a meeting's current transcript, for the library and for citation checks. A deleted
//! meeting has no page.

use lifefs_core::{MeetingId, Segment};
use sqlx::Row;

use crate::{Result, Store};

/// One transcript segment. `seq` is its index in the meeting's current transcript, from 0.
#[derive(Debug, Clone)]
pub struct TranscriptLine {
    pub seq: u32,
    pub speaker: String,
    pub start_ms: u64,
    pub end_ms: u64,
    pub text: String,
}

#[derive(Debug, Clone)]
pub struct TranscriptPage {
    pub lines: Vec<TranscriptLine>,
    /// Lines in the whole transcript.
    pub total_lines: u32,
}

impl Store {
    /// Lines `offset..offset + limit` of the meeting's current transcript. `None` when the
    /// meeting is unknown or deleted; an empty page when it has no transcript yet.
    ///
    /// # Errors
    /// [`crate::Error::Database`].
    pub async fn transcript_page(
        &self,
        meeting: MeetingId,
        offset: u32,
        limit: u32,
    ) -> Result<Option<TranscriptPage>> {
        let Some(row) = sqlx::query(
            "SELECT t.transcript -> 'segments' AS segments
             FROM meetings m
             LEFT JOIN meeting_transcripts t
               ON t.meeting_id = m.id AND t.input_revision = m.input_revision
             WHERE m.id = $1
               AND NOT EXISTS (SELECT 1 FROM meeting_deletions d WHERE d.meeting_id = m.id)",
        )
        .bind(meeting.as_uuid())
        .fetch_optional(&self.pool)
        .await?
        else {
            return Ok(None);
        };
        let stored: Option<serde_json::Value> = row.try_get("segments")?;
        let segments: Vec<Segment> = match stored {
            Some(segments) => serde_json::from_value(segments)?,
            None => Vec::new(),
        };
        let total_lines = u32::try_from(segments.len()).unwrap_or(u32::MAX);
        let lines = segments
            .into_iter()
            .enumerate()
            .skip(offset as usize)
            .take(limit as usize)
            .map(|(index, segment)| transcript_line(index, segment))
            .collect();
        Ok(Some(TranscriptPage { lines, total_lines }))
    }

    /// Whether transcript line `seq` exists, for a citation check.
    ///
    /// # Errors
    /// [`crate::Error::Database`].
    pub async fn transcript_line_exists(&self, meeting: MeetingId, seq: u32) -> Result<bool> {
        let page = self.transcript_page(meeting, seq, 1).await?;
        Ok(page.is_some_and(|page| !page.lines.is_empty()))
    }
}

fn transcript_line(index: usize, segment: Segment) -> TranscriptLine {
    TranscriptLine {
        seq: u32::try_from(index).unwrap_or(u32::MAX),
        speaker: segment.speaker,
        start_ms: seconds_to_ms(segment.start_s),
        end_ms: seconds_to_ms(segment.end_s),
        text: segment.text,
    }
}

#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "clamped to 0 and far below u64::MAX"
)]
fn seconds_to_ms(seconds: f64) -> u64 {
    (seconds.max(0.0) * 1000.0).round() as u64
}
