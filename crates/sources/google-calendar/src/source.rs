//! One signed-in account as a [`Source`]: each pull lists the events in a window around now and
//! stores every event version as one observation.

use jiff::{SignedDuration, Timestamp};
use lifefs_core::SourceKind;
use lifefs_google_oauth::OAuthClient;
use lifefs_google_oauth::scopes::CALENDAR_EVENTS_READONLY;
use lifefs_source_sdk::{
    Backlog, ObservationSink, PullFault, PullOutcome, Source, SourceError, SourceObservation,
};
use oauth2::RefreshToken;
use serde::{Deserialize, Serialize};

use crate::api::{EVENTS_URL, EventsRequest, events_page};
use crate::event::{ApiEvent, StoredBody};

/// How far back the first pull reaches, and the most any pull reaches back.
const MAX_LOOKBACK: SignedDuration = SignedDuration::from_hours(30 * 24);
/// Later pulls reach this far before the last one, so late edits to a finished call's event land.
const OVERLAP_LOOKBACK: SignedDuration = SignedDuration::from_hours(24);
const LOOKAHEAD: SignedDuration = SignedDuration::from_hours(7 * 24);
/// 20 pages of 250: mrec's cap of 5,000 events per read.
const MAX_PAGES: usize = 20;

/// Where the last finished pull left off. Each pull lists the whole window again, because an
/// event created long ago enters the window unchanged; the store makes an unchanged version a
/// no-op.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CalendarCursor {
    pub pulled_at: Timestamp,
}

/// One account's primary calendar. `Debug` hides the refresh token.
#[derive(Debug)]
pub struct GoogleCalendar {
    client: OAuthClient,
    account: String,
    /// oauth2's type, whose `Debug` redacts the value.
    refresh_token: RefreshToken,
    events_url: String,
}

impl GoogleCalendar {
    #[must_use]
    pub fn new(client: OAuthClient, account: String, refresh_token: String) -> Self {
        Self {
            client,
            account,
            refresh_token: RefreshToken::new(refresh_token),
            events_url: EVENTS_URL.to_owned(),
        }
    }

    /// Reads events from `events_url`, for live runs against a local fake of the Calendar API.
    #[must_use]
    pub fn with_events_url(mut self, events_url: String) -> Self {
        self.events_url = events_url;
        self
    }

    fn observation(&self, event: serde_json::Value) -> Result<SourceObservation, SourceError> {
        let keys = ApiEvent::deserialize(&event).map_err(|error| SourceError::Fault {
            fault: PullFault::Unreadable,
            detail: format!("an event did not parse: {:?}", error.classify()),
        })?;
        let stream_key = format!("{}/{}", self.account, keys.id);
        // A new `updated` is a new version: observations are immutable.
        let external_id = format!("{stream_key}@{}", keys.updated);
        let body = StoredBody {
            account: self.account.clone(),
            event,
        };
        SourceObservation::new(external_id, stream_key, keys.observed_at(), &body).map_err(
            |error| SourceError::Fault {
                fault: PullFault::Unreadable,
                detail: error.to_string(),
            },
        )
    }
}

impl Source for GoogleCalendar {
    const KIND: SourceKind = SourceKind::GoogleCalendar;

    type Cursor = CalendarCursor;

    async fn pull(
        &self,
        cursor: Option<CalendarCursor>,
        sink: &mut ObservationSink,
    ) -> Result<PullOutcome<CalendarCursor>, SourceError> {
        let now = Timestamp::now();
        let earliest = now.saturating_sub(MAX_LOOKBACK).unwrap_or(now);
        let time_min = cursor
            .and_then(|cursor| cursor.pulled_at.checked_sub(OVERLAP_LOOKBACK).ok())
            .map_or(earliest, |from| from.max(earliest));
        let time_max = now.saturating_add(LOOKAHEAD).unwrap_or(now);
        // The account's token may also open Drive; the calendar reads get a token for events only.
        let access_token = self
            .client
            .narrowed_access_token(self.refresh_token.secret(), CALENDAR_EVENTS_READONLY)
            .await?
            .access_token;
        let mut page_token: Option<String> = None;
        for _ in 0..MAX_PAGES {
            let request = EventsRequest {
                time_min,
                time_max,
                page_token: page_token.as_deref(),
            };
            let page = events_page(
                self.client.http(),
                &self.events_url,
                &access_token,
                &request,
            )
            .await?;
            for event in page.items {
                sink.push(self.observation(event)?);
            }
            page_token = page.next_page_token;
            if page_token.is_none() {
                break;
            }
        }
        // Past the page cap the rest of the window is left out: listing again would return the
        // same first pages, so the pull reports caught up.
        Ok(PullOutcome {
            cursor: CalendarCursor { pulled_at: now },
            backlog: Backlog::CaughtUp,
        })
    }
}
