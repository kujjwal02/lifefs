//! `MatchCalendar`: the calendar crate's pure match over the events stored as observations. No
//! call to Google; the server's pull keeps the events fresh (decision 13).

use jiff::SignedDuration;
use lifefs_core::{InputRevision, MeetingId, SourceKind};
use lifefs_source_google_calendar::{
    CalendarMatch, CallWindow, NoMatchReason, latest_events, match_call,
};
use lifefs_store::{CalendarMatchRecord, Store};

use crate::fault::StepFault;
use crate::transcribe;

/// Events are stored at their start time. An event that started this long before the call can
/// still overlap it; a whole working day covers every meeting mc ever matched.
const EVENT_LOOKBACK: SignedDuration = SignedDuration::from_hours(24);

pub(crate) async fn run(
    store: &Store,
    meeting: MeetingId,
    revision: InputRevision,
) -> Result<(), StepFault> {
    let kept = transcribe::kept(store, meeting, revision).await?;
    let call = CallWindow::of(&kept.transcript);
    let histories = store
        .stream_histories(
            SourceKind::GoogleCalendar,
            call.started_at - EVENT_LOOKBACK,
            call.ended_at,
        )
        .await
        .map_err(|error| StepFault::store(&error))?;
    let (events, unreadable_count) = latest_events(
        histories
            .iter()
            .map(|observation| (observation.id, &observation.body)),
    );
    // The accounts with Calendar on, in match order: on an equal match the first names the call.
    let accounts = store
        .calendar_match_order()
        .await
        .map_err(|error| StepFault::store(&error))?;
    let outcome = match_call(&call, &events, &accounts);
    let record = match outcome {
        CalendarMatch::Matched(event) => CalendarMatchRecord::Matched {
            event_observation: event.observation_id,
            title: event.title,
            invited_names: event
                .invited
                .into_iter()
                .map(|invitee| invitee.name)
                .collect(),
        },
        CalendarMatch::Unmatched(reason) => CalendarMatchRecord::Unmatched(match reason {
            NoMatchReason::Huddle => lifefs_store::NoMatchReason::Huddle,
            NoMatchReason::NoAccount => lifefs_store::NoMatchReason::NoAccount,
            NoMatchReason::NoOverlappingEvent => lifefs_store::NoMatchReason::NoOverlappingEvent,
        }),
    };
    store
        .put_calendar_match(meeting, revision, &record)
        .await
        .map_err(|error| StepFault::store(&error))?;
    log_matched(&record, unreadable_count);
    Ok(())
}

fn log_matched(record: &CalendarMatchRecord, unreadable_count: usize) {
    let outcome = match record {
        CalendarMatchRecord::Matched { .. } => "matched",
        CalendarMatchRecord::Unmatched(lifefs_store::NoMatchReason::Huddle) => "huddle",
        CalendarMatchRecord::Unmatched(lifefs_store::NoMatchReason::NoAccount) => "no_account",
        CalendarMatchRecord::Unmatched(lifefs_store::NoMatchReason::NoOverlappingEvent) => {
            "no_overlapping_event"
        }
    };
    tracing::info!(
        pipeline.outcome = outcome,
        calendar.unreadable_events = unreadable_count,
        "calendar match stored"
    );
}
