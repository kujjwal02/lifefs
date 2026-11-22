//! What a meeting `lifefs import mc` brought in gives its steps (decision 99): the mc row id, how
//! mc transcribed the transcript its note held, and the calendar match mc froze. History is never
//! matched again, so an imported meeting's match is mc's until a lifefs match replaces it.

use lifefs_core::legacy::LegacyMeetingId;
use lifefs_core::{
    ClosedSet as _, InputRevision, MeetingId, ObservationId, SourceKind, TranscriptionSource,
};
use sqlx::PgPool;

use super::{CalendarMatchRecord, NoMatchReason};
use crate::{Error, Result, Store};

/// The mc facts behind a transcript read from an mc note.
#[derive(Debug, Clone, PartialEq)]
pub struct ImportedNoteSource {
    pub legacy_id: LegacyMeetingId,
    /// `None`: no import has stored the note's transcription keys, because the transcript was
    /// imported before lifefs read them, or the note has since become unreadable or gone.
    pub transcription: Option<TranscriptionSource>,
}

impl Store {
    /// The mc facts behind the meeting's transcript at `revision`, when `lifefs import mc` read
    /// that transcript from an mc note. `None` for any other transcript, or none.
    ///
    /// # Errors
    /// [`Error::Database`], or [`Error::Corrupt`] when the stored transcription does not parse.
    pub async fn imported_note_source(
        &self,
        meeting: MeetingId,
        revision: InputRevision,
    ) -> Result<Option<ImportedNoteSource>> {
        let row = sqlx::query!(
            r#"SELECT l.legacy_mc_id, x.transcription AS "transcription?"
               FROM meeting_transcripts t
               JOIN legacy_mc_meetings l ON l.meeting_id = t.meeting_id
               LEFT JOIN legacy_mc_transcriptions x ON x.meeting_id = t.meeting_id
               WHERE t.meeting_id = $1 AND t.input_revision = $2 AND t.provenance = 'mc_note'"#,
            meeting.as_uuid(),
            revision.as_i64(),
        )
        .fetch_optional(&self.pool)
        .await?;
        let Some(row) = row else {
            return Ok(None);
        };
        let transcription = row
            .transcription
            .map(serde_json::from_value)
            .transpose()
            .map_err(|_| Error::Corrupt {
                field: "legacy_mc_transcriptions.transcription",
            })?;
        Ok(Some(ImportedNoteSource {
            legacy_id: LegacyMeetingId::from_i64(row.legacy_mc_id),
            transcription,
        }))
    }

    /// Whether `lifefs import mc` brought the meeting in.
    ///
    /// # Errors
    /// [`Error::Database`].
    pub async fn is_mc_imported(&self, meeting: MeetingId) -> Result<bool> {
        Ok(sqlx::query_scalar!(
            r#"SELECT EXISTS (SELECT 1 FROM legacy_mc_meetings WHERE meeting_id = $1)
                 AS "is_imported!""#,
            meeting.as_uuid(),
        )
        .fetch_one(&self.pool)
        .await?)
    }
}

/// The calendar match mc froze for an imported meeting, with the snapshot observation as its
/// event. mc's `no_event` is a call no event overlapped.
pub(super) async fn frozen_calendar_match(
    pool: &PgPool,
    meeting: MeetingId,
) -> Result<Option<CalendarMatchRecord>> {
    let row = sqlx::query!(
        r#"SELECT c.outcome, o.id AS "event_observation?", c.title, c.invited_names
           FROM calendar_matches c
           LEFT JOIN observations o
             ON o.source_id = $2 AND o.external_id = c.observation_external_id
           WHERE c.meeting_id = $1"#,
        meeting.as_uuid(),
        SourceKind::McLegacy.as_str(),
    )
    .fetch_optional(pool)
    .await?;
    let Some(row) = row else {
        return Ok(None);
    };
    let record = match (row.outcome.as_str(), row.event_observation) {
        ("matched", Some(event)) => CalendarMatchRecord::Matched {
            event_observation: ObservationId::from_uuid(event),
            title: row.title,
            invited_names: serde_json::from_value(row.invited_names)?,
        },
        ("no_event", _) => CalendarMatchRecord::Unmatched(NoMatchReason::NoOverlappingEvent),
        _ => {
            return Err(Error::Corrupt {
                field: "calendar_matches.outcome",
            });
        }
    };
    Ok(Some(record))
}
