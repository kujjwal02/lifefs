//! mc's `calendar_match_json`: the event as it was at match time. Stored as an mc-legacy
//! observation, plus a derived match record. History is never matched again: an edited or
//! deleted event would change titles and note paths.

use jiff::Timestamp;
use lifefs_core::SourceKind;
use lifefs_core::legacy::LegacyMeetingId;
use serde::Deserialize;
use serde::de::IgnoredAny;

use crate::jobs_db::McRow;
use crate::meetings::RowFault;
use crate::records::{CalendarMatchOutcome, CalendarMatchRecord, ImportRecord, ObservationRecord};
use crate::report::ProblemKind;

/// mc `pipeline::calendar::CalendarMatch`, read for the derived record's ids only.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StoredMatch {
    event: Option<StoredEvent>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StoredEvent {
    title: Option<String>,
    /// Matches stored before mc split invitees from joiners call this `attendees`. The
    /// observation keeps the list; the match record does not need it.
    #[serde(alias = "attendees")]
    #[expect(dead_code, reason = "read only to accept the stored shape")]
    invited: IgnoredAny,
    account: String,
    event_id: String,
}

/// The observation and the match record, or `None` for a row mc never matched. mc kept no
/// match time, so the observation takes the row's creation time.
pub(crate) fn calendar_records(
    row: &McRow,
    legacy_id: LegacyMeetingId,
    stream_key: &str,
    row_created_at: Timestamp,
) -> Result<Option<(ImportRecord, ImportRecord)>, RowFault> {
    let Some(raw) = &row.calendar_match_json else {
        return Ok(None);
    };
    let mut deserializer = serde_json::Deserializer::from_str(raw);
    let stored: StoredMatch =
        serde_path_to_error::deserialize(&mut deserializer).map_err(|error| {
            RowFault::Problem(ProblemKind::UnexpectedShape {
                at: format!("calendar_match_json {}", error.path()),
            })
        })?;
    let external_id = format!("{}/calendar-match", legacy_id.as_i64());
    let outcome = match stored.event {
        Some(event) => CalendarMatchOutcome::Matched {
            account: event.account,
            event_id: event.event_id,
            title: event.title,
        },
        None => CalendarMatchOutcome::NoEvent,
    };
    let observation = ObservationRecord::new(
        SourceKind::McLegacy,
        external_id.clone(),
        stream_key.to_owned(),
        row_created_at,
        raw.clone(),
    );
    let found = CalendarMatchRecord {
        legacy_id,
        observation_external_id: external_id,
        outcome,
    };
    Ok(Some((
        ImportRecord::Observation(observation),
        ImportRecord::CalendarMatch(found),
    )))
}
