//! A stored calendar event version, read back from its observation body. The body is
//! `{"account": <email>, "event": <the Calendar API event as Google sent it>}`, so a parser fix can
//! read every stored version again.

use std::collections::BTreeMap;

use jiff::Timestamp;
use jiff::civil::Date;
use lifefs_core::ObservationId;
use serde::{Deserialize, Serialize};

use crate::meet_code::MeetCode;

/// The observation body this source writes.
#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct StoredBody<E> {
    pub account: String,
    pub event: E,
}

/// The fields of a Calendar API event that lifefs reads. Unknown fields are ignored: the stored
/// body is Google's, and Google adds fields.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ApiEvent {
    pub id: String,
    pub updated: Timestamp,
    #[serde(default)]
    pub status: EventStatus,
    pub summary: Option<String>,
    pub start: Option<ApiEventTime>,
    pub end: Option<ApiEventTime>,
    #[serde(default)]
    pub attendees: Vec<ApiAttendee>,
    pub hangout_link: Option<String>,
    pub conference_data: Option<ConferenceData>,
}

/// `date_time` for timed events, `date` alone for all-day ones.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ApiEventTime {
    pub date_time: Option<Timestamp>,
    pub date: Option<Date>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ApiAttendee {
    email: Option<String>,
    display_name: Option<String>,
    #[serde(rename = "self", default)]
    is_self: bool,
    /// Meeting rooms and other resources.
    #[serde(default)]
    resource: bool,
    response_status: Option<InviteResponse>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ConferenceData {
    #[serde(default)]
    entry_points: Vec<EntryPoint>,
}

#[derive(Debug, Clone, Deserialize)]
struct EntryPoint {
    uri: Option<String>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum EventStatus {
    #[default]
    Confirmed,
    Tentative,
    Cancelled,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum InviteResponse {
    NeedsAction,
    Declined,
    Tentative,
    Accepted,
    /// A status Google adds later must not fail the whole event.
    #[serde(other)]
    Unrecognised,
}

/// A person the event invites, rooms left out. Being invited says nothing about joining.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Invitee {
    /// The display name, else the email.
    pub name: String,
    pub response: Option<InviteResponse>,
}

/// The latest stored version of one event, as matching reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CalendarEvent {
    /// The observation this version came from, for the derived record to cite.
    pub observation_id: ObservationId,
    /// The signed-in account whose calendar holds the event.
    pub account: String,
    pub event_id: String,
    pub updated: Timestamp,
    pub status: EventStatus,
    /// Whitespace collapsed; `None` when empty.
    pub title: Option<String>,
    /// `None` for all-day events and cancelled ones Google sends without times.
    pub timed: Option<(Timestamp, Timestamp)>,
    pub invited: Vec<Invitee>,
    /// The account's own attendee row declined.
    pub is_declined_by_account: bool,
    /// Codes of the Meet links in `hangoutLink` and the conference entry points.
    pub meet_codes: Vec<MeetCode>,
}

impl ApiEvent {
    /// When the event happens, for the observation's `observed_at`: the start, the all-day date at
    /// 00:00 UTC, or the update time for a cancellation sent without times.
    pub(crate) fn observed_at(&self) -> Timestamp {
        let start = self.start.as_ref();
        start
            .and_then(|start| start.date_time)
            .or_else(|| {
                start
                    .and_then(|start| start.date)
                    .and_then(|date| date.to_zoned(jiff::tz::TimeZone::UTC).ok())
                    .map(|zoned| zoned.timestamp())
            })
            .unwrap_or(self.updated)
    }

    fn into_event(self, observation_id: ObservationId, account: String) -> CalendarEvent {
        let timed = self
            .start
            .as_ref()
            .and_then(|start| start.date_time)
            .zip(self.end.as_ref().and_then(|end| end.date_time));
        let is_declined_by_account = self.attendees.iter().any(|attendee| {
            attendee.is_self && attendee.response_status == Some(InviteResponse::Declined)
        });
        let mut meet_codes: Vec<MeetCode> = self
            .hangout_link
            .iter()
            .chain(
                self.conference_data
                    .iter()
                    .flat_map(|conference| &conference.entry_points)
                    .filter_map(|entry_point| entry_point.uri.as_ref()),
            )
            .filter_map(|link| MeetCode::from_link(link))
            .collect();
        meet_codes.sort();
        meet_codes.dedup();
        let invited = self
            .attendees
            .into_iter()
            .filter(|attendee| !attendee.resource)
            .filter_map(|attendee| {
                Some(Invitee {
                    name: attendee.display_name.or(attendee.email)?,
                    response: attendee.response_status,
                })
            })
            .collect();
        CalendarEvent {
            observation_id,
            account,
            event_id: self.id,
            updated: self.updated,
            status: self.status,
            title: self
                .summary
                .map(|summary| summary.split_whitespace().collect::<Vec<_>>().join(" "))
                .filter(|summary| !summary.is_empty()),
            timed,
            invited,
            is_declined_by_account,
            meet_codes,
        }
    }
}

/// The latest version of each event among stored observation bodies of this source: the one
/// with the greatest `updated`, ties to the later observation id. Also returns how many bodies did
/// not parse, so the caller can report them without their content.
#[must_use]
pub fn latest_events<'a>(
    observations: impl IntoIterator<Item = (ObservationId, &'a serde_json::Value)>,
) -> (Vec<CalendarEvent>, usize) {
    let mut latest: BTreeMap<(String, String), CalendarEvent> = BTreeMap::new();
    let mut unreadable = 0;
    for (observation_id, body) in observations {
        let Ok(stored) = StoredBody::<ApiEvent>::deserialize(body) else {
            unreadable += 1;
            continue;
        };
        let event = stored.event.into_event(observation_id, stored.account);
        let key = (event.account.clone(), event.event_id.clone());
        let is_newer = latest.get(&key).is_none_or(|known| {
            (event.updated, event.observation_id) > (known.updated, known.observation_id)
        });
        if is_newer {
            latest.insert(key, event);
        }
    }
    (latest.into_values().collect(), unreadable)
}
