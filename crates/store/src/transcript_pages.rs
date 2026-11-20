//! Pages of a meeting's current transcript, for the library and for citation checks. A deleted
//! meeting has no page. Postgres pages the stored segments, so a page never loads the whole
//! transcript into the server.

use std::collections::HashSet;

use lifefs_core::{MeetingId, Segment};
use sqlx::Row;
use uuid::Uuid;

use crate::{Result, Store};

/// One transcript segment. `seq` is its index in the meeting's current transcript, from 0.
#[derive(Debug, Clone)]
pub struct TranscriptLine {
    pub seq: u32,
    pub speaker: String,
    /// The call's speaker separation number of a remote speech line. `None` for a caption line,
    /// a mic line, and a remote line no speaker turn covers.
    pub speaker_number: Option<u8>,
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
        // Postgres cuts the page out of the stored JSON, so only the page's segments reach Rust.
        let Some(row) = sqlx::query(
            "SELECT coalesce(jsonb_array_length(t.transcript -> 'segments'), 0) AS total_lines,
                    (SELECT coalesce(jsonb_agg(page.segment ORDER BY page.position), '[]')
                     FROM (SELECT segment, position
                           FROM jsonb_array_elements(t.transcript -> 'segments')
                             WITH ORDINALITY AS segments (segment, position)
                           ORDER BY position OFFSET $2 LIMIT $3) AS page) AS segments
             FROM meetings m
             LEFT JOIN meeting_transcripts t
               ON t.meeting_id = m.id AND t.input_revision = m.input_revision
             WHERE m.id = $1
               AND NOT EXISTS (SELECT 1 FROM meeting_deletions d WHERE d.meeting_id = m.id)",
        )
        .bind(meeting.as_uuid())
        .bind(i64::from(offset))
        .bind(i64::from(limit))
        .fetch_optional(&self.pool)
        .await?
        else {
            return Ok(None);
        };
        let total_lines: i32 = row.try_get("total_lines")?;
        let segments: Vec<Segment> = serde_json::from_value(row.try_get("segments")?)?;
        let lines = segments
            .into_iter()
            .zip(offset..)
            .map(|(segment, seq)| transcript_line(seq, segment))
            .collect();
        Ok(Some(TranscriptPage {
            lines,
            total_lines: u32::try_from(total_lines).map_err(|_| crate::Error::Corrupt {
                field: "total_lines",
            })?,
        }))
    }

    /// Which of the cited transcript lines exist, for a citation check, in one query. Counts
    /// the stored segments without reading them. A deleted or missing meeting has no lines.
    ///
    /// # Errors
    /// [`crate::Error::Database`].
    pub async fn stored_transcript_lines(
        &self,
        lines: &[(MeetingId, u32)],
    ) -> Result<HashSet<(MeetingId, u32)>> {
        let meetings: Vec<Uuid> = lines.iter().map(|(meeting, _)| meeting.as_uuid()).collect();
        let seqs: Vec<i64> = lines.iter().map(|(_, seq)| i64::from(*seq)).collect();
        let rows = sqlx::query(
            "SELECT cited.meeting_id, cited.seq
             FROM unnest($1::uuid[], $2::bigint[]) AS cited (meeting_id, seq)
             JOIN meetings m ON m.id = cited.meeting_id
             JOIN meeting_transcripts t
               ON t.meeting_id = m.id AND t.input_revision = m.input_revision
             WHERE jsonb_array_length(t.transcript -> 'segments') > cited.seq
               AND NOT EXISTS (SELECT 1 FROM meeting_deletions d WHERE d.meeting_id = m.id)",
        )
        .bind(&meetings)
        .bind(&seqs)
        .fetch_all(&self.pool)
        .await?;
        rows.iter()
            .map(|row| {
                let seq: i64 = row.try_get("seq")?;
                let seq = u32::try_from(seq).map_err(|_| crate::Error::Corrupt { field: "seq" })?;
                Ok((MeetingId::from_uuid(row.try_get("meeting_id")?), seq))
            })
            .collect()
    }
}

fn transcript_line(seq: u32, segment: Segment) -> TranscriptLine {
    TranscriptLine {
        seq,
        speaker: segment.speaker,
        speaker_number: segment.speaker_number,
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
