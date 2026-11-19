//! What the reminder routes need from the store, and the Postgres side of it: the calendar
//! events stored as observations, the open calls and the stored deliveries go into core's pure
//! `due`. No call to Google; the server's pull keeps the events fresh.

use jiff::{SignedDuration, Timestamp};
use lifefs_core::SourceKind;
use lifefs_core::reminder::{
    CalendarOccurrence, DueReminder, FOLLOW_UP_AFTER_MS, LiveRecording, OccurrenceKey,
    RecordedEvent, ReminderDelivery, ReminderStage, STAGE_GRACE_MS, due,
};
use lifefs_source_google_calendar::{CalendarEvent, EventStatus, latest_events};
use lifefs_store::{OpenCall, OpenCallPause, ReminderClaim, ReminderOutcome, Store};

use crate::call_port::CallStoreError;

#[async_trait::async_trait]
pub trait ReminderStore: Send + Sync + 'static {
    /// The reminders a desktop may claim at `now`.
    async fn due_reminders(&self, now: Timestamp) -> Result<Vec<DueReminder>, CallStoreError>;

    async fn claim_reminder(
        &self,
        occurrence_key: &OccurrenceKey,
        stage: ReminderStage,
        stage_closes_at: Timestamp,
    ) -> Result<ReminderClaim, CallStoreError>;

    async fn record_reminder_outcome(
        &self,
        occurrence_key: &OccurrenceKey,
        stage: ReminderStage,
        outcome: ReminderOutcome,
    ) -> Result<ReminderDelivery, CallStoreError>;
}

#[async_trait::async_trait]
impl ReminderStore for Store {
    async fn due_reminders(&self, now: Timestamp) -> Result<Vec<DueReminder>, CallStoreError> {
        // Events are stored at their start time. An event that started before the end of the
        // second band, or starts within the grace, is the only kind `due` can pick.
        let earliest_start = now - SignedDuration::from_millis(FOLLOW_UP_AFTER_MS + STAGE_GRACE_MS);
        let latest_start = now + SignedDuration::from_millis(STAGE_GRACE_MS);
        let histories = self
            .stream_histories(SourceKind::GoogleCalendar, earliest_start, latest_start)
            .await?;
        let (events, unreadable_count) = latest_events(
            histories
                .iter()
                .map(|observation| (observation.id, &observation.body)),
        );
        let open_calls = self.open_calls().await?;
        let deliveries = self.open_reminder_deliveries(now).await?;
        let recordings: Vec<LiveRecording> = open_calls
            .iter()
            .map(|call| live_recording(call, &events))
            .collect();
        let mut occurrences: Vec<CalendarOccurrence> =
            events.iter().filter_map(occurrence).collect();
        occurrences.sort_by(|a, b| (a.starts_at, &a.event_id).cmp(&(b.starts_at, &b.event_id)));
        let reminders = due(now, &occurrences, &recordings, &deliveries);
        tracing::debug!(
            reminder.due_count = reminders.len(),
            calendar.unreadable_events = unreadable_count,
            "due reminders read"
        );
        Ok(reminders)
    }

    async fn claim_reminder(
        &self,
        occurrence_key: &OccurrenceKey,
        stage: ReminderStage,
        stage_closes_at: Timestamp,
    ) -> Result<ReminderClaim, CallStoreError> {
        Ok(Store::claim_reminder(self, occurrence_key, stage, stage_closes_at).await?)
    }

    async fn record_reminder_outcome(
        &self,
        occurrence_key: &OccurrenceKey,
        stage: ReminderStage,
        outcome: ReminderOutcome,
    ) -> Result<ReminderDelivery, CallStoreError> {
        Ok(Store::record_reminder_outcome(self, occurrence_key, stage, outcome).await?)
    }
}

/// A timed event the owner may attend. A cancelled or declined event never reminds.
fn occurrence(event: &CalendarEvent) -> Option<CalendarOccurrence> {
    let (starts_at, ends_at) = event.timed?;
    let is_attended = match event.status {
        EventStatus::Confirmed | EventStatus::Tentative => !event.is_declined_by_account,
        EventStatus::Cancelled => false,
    };
    is_attended.then(|| CalendarOccurrence {
        event_id: event.event_id.clone(),
        title: event.title.clone().unwrap_or_default(),
        starts_at,
        ends_at,
    })
}

/// A call records an event when its meeting key is one of the event's Meet codes. A huddle, or a
/// Meet call no event links to, is a recording of an unknown meeting.
fn live_recording(call: &OpenCall, events: &[CalendarEvent]) -> LiveRecording {
    let recorded = events
        .iter()
        .find(|event| {
            event
                .meet_codes
                .iter()
                .any(|code| code.as_str() == call.meeting_key)
        })
        .map_or(RecordedEvent::Unconfirmed, |event| {
            RecordedEvent::Confirmed {
                event_id: event.event_id.clone(),
            }
        });
    match call.pause {
        OpenCallPause::Running => LiveRecording::Recording(recorded),
        OpenCallPause::Paused => LiveRecording::Paused(recorded),
    }
}
