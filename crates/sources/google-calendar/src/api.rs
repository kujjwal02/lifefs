//! One page of the Calendar API events list, with HTTP statuses mapped to source errors. From mc
//! `crates/pipeline/src/google.rs` (`overlapping_events`:639).

use jiff::Timestamp;
use lifefs_source_sdk::{AuthProblem, PullFault, SourceError};
use oauth2::AccessToken;
use oauth2::reqwest::{self, StatusCode};
use serde::Deserialize;
use url::Url;

/// Where the events list is read, unless a live run points the source at a local fake.
pub(crate) const EVENTS_URL: &str =
    "https://www.googleapis.com/calendar/v3/calendars/primary/events";
const PAGE_SIZE: &str = "250";

/// The window and page one request asks for.
pub(crate) struct EventsRequest<'a> {
    pub time_min: Timestamp,
    pub time_max: Timestamp,
    pub page_token: Option<&'a str>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct EventsPage {
    #[serde(default)]
    pub items: Vec<serde_json::Value>,
    pub next_page_token: Option<String>,
}

#[derive(Deserialize)]
struct ApiErrorBody {
    error: ApiError,
}

#[derive(Deserialize)]
struct ApiError {
    #[serde(default)]
    errors: Vec<ApiErrorDetail>,
}

#[derive(Deserialize)]
struct ApiErrorDetail {
    #[serde(default)]
    reason: String,
}

/// Events on the account's primary calendar that overlap the window, recurring ones expanded,
/// cancelled ones included so a cancellation is stored as a new version.
pub(crate) async fn events_page(
    http: &reqwest::Client,
    events_url: &str,
    access_token: &AccessToken,
    request: &EventsRequest<'_>,
) -> Result<EventsPage, SourceError> {
    let mut url = Url::parse(events_url).map_err(|error| unreadable(error.to_string()))?;
    {
        let mut query = url.query_pairs_mut();
        query
            .append_pair("timeMin", &request.time_min.to_string())
            .append_pair("timeMax", &request.time_max.to_string())
            .append_pair("singleEvents", "true")
            .append_pair("showDeleted", "true")
            // Leaves out focus time, out of office and working location.
            .append_pair("eventTypes", "default")
            .append_pair("maxResults", PAGE_SIZE);
        if let Some(page_token) = request.page_token {
            query.append_pair("pageToken", page_token);
        }
    }
    let response = http
        .get(url)
        .bearer_auth(access_token.secret())
        .send()
        .await
        .map_err(network)?;
    let status = response.status();
    let body = response.bytes().await.map_err(network)?;
    if status.is_success() {
        // The parse error's text can quote the reply, so only its category is kept.
        return serde_json::from_slice(&body).map_err(|error| {
            unreadable(format!(
                "the events list did not parse: {:?}",
                error.classify()
            ))
        });
    }
    Err(refusal(status, &body))
}

fn refusal(status: StatusCode, body: &[u8]) -> SourceError {
    let reasons: Vec<String> = serde_json::from_slice::<ApiErrorBody>(body)
        .map(|body| {
            body.error
                .errors
                .into_iter()
                .map(|detail| detail.reason)
                .collect()
        })
        .unwrap_or_default();
    let has_reason = |wanted: &str| reasons.iter().any(|reason| reason == wanted);
    match status {
        StatusCode::UNAUTHORIZED => SourceError::NeedsAuth {
            problem: AuthProblem::Revoked,
        },
        // A 403 is also a rate limit, which clears by itself; only a missing scope needs sign-in.
        StatusCode::FORBIDDEN if has_reason("insufficientPermissions") => SourceError::NeedsAuth {
            problem: AuthProblem::MissingScope,
        },
        StatusCode::FORBIDDEN | StatusCode::TOO_MANY_REQUESTS => SourceError::Fault {
            fault: PullFault::RateLimited,
            detail: format!("status {status}"),
        },
        _ if status.is_server_error() => SourceError::Fault {
            fault: PullFault::Service,
            detail: format!("status {status}"),
        },
        _ => unreadable(format!("unexpected status {status}")),
    }
}

fn network(error: reqwest::Error) -> SourceError {
    SourceError::Fault {
        fault: PullFault::Network,
        detail: error.without_url().to_string(),
    }
}

fn unreadable(detail: String) -> SourceError {
    SourceError::Fault {
        fault: PullFault::Unreadable,
        detail,
    }
}
