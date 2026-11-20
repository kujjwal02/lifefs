//! The `search_meetings` tool: full-text search over titles, transcript text (decision 31) and
//! the newest revision of each note, one result per meeting in rank order.

use std::collections::HashSet;

use lifefs_core::MeetingId;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::calls::{ToolFailure, as_json, parsed};
use super::meeting_port::{MeetingPortError, MeetingSummary};
use crate::app::AppState;
use crate::store_port::{SearchQuery, SearchTarget, StoreError};

const DEFAULT_SEARCH_LIMIT: u32 = 10;
const MAX_SEARCH_LIMIT: u32 = 50;
/// The store refuses more than 64 terms. A term takes at least one character and a separator,
/// so 128 characters hold at most 64.
const MAX_QUERY_CHARS: usize = 128;
/// Hits read per meeting returned: a meeting can match in its title and in many lines.
const HITS_PER_MEETING: u32 = 4;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SearchArguments {
    query: String,
    limit: Option<u32>,
}

/// A meeting that matched a search, with the snippet of its best hit.
#[derive(Serialize)]
struct SearchMatch {
    #[serde(flatten)]
    meeting: MeetingSummary,
    snippet: String,
}

/// One hit that names a meeting, from either index.
struct MeetingHit {
    meeting: MeetingId,
    rank: f32,
    snippet: String,
}

pub(super) async fn search_meetings(
    app: &AppState,
    arguments: &Value,
) -> Result<Value, ToolFailure> {
    let SearchArguments { query, limit } = parsed(arguments)?;
    let limit = limit.unwrap_or(DEFAULT_SEARCH_LIMIT);
    if !(1..=MAX_SEARCH_LIMIT).contains(&limit) {
        return Err(ToolFailure::InvalidArguments(format!(
            "limit must be 1 to {MAX_SEARCH_LIMIT}"
        )));
    }
    let char_count = query.chars().count();
    if char_count == 0 || char_count > MAX_QUERY_CHARS {
        return Err(ToolFailure::InvalidArguments(format!(
            "query must be 1 to {MAX_QUERY_CHARS} characters"
        )));
    }
    let mut hits = meeting_hits(app, query, limit).await?;
    // Both indexes rank with unnormalized `ts_rank_cd` (title A, note B, line D), so a long
    // note that repeats a term can outrank a title match.
    hits.sort_by(|left, right| right.rank.total_cmp(&left.rank));
    let mut seen = HashSet::new();
    let mut matches = Vec::new();
    let wanted = usize::try_from(limit).unwrap_or(usize::MAX);
    for hit in hits {
        if matches.len() >= wanted {
            break;
        }
        if !seen.insert(hit.meeting) {
            continue;
        }
        // The library hides a deleted meeting; the search index still holds its text.
        match app.meetings.meeting(hit.meeting.as_uuid()).await {
            Ok(detail) => matches.push(SearchMatch {
                meeting: MeetingSummary {
                    id: detail.id,
                    title: detail.title,
                    started_at: detail.started_at,
                    ended_at: detail.ended_at,
                },
                snippet: hit.snippet,
            }),
            Err(MeetingPortError::NotFound) => {}
            Err(error) => return Err(error.into()),
        }
    }
    Ok(json!({ "meetings": as_json(&matches)? }))
}

/// The title and line hits, then the note hits. A line whose call has no meeting yet is left
/// out.
async fn meeting_hits(
    app: &AppState,
    text: String,
    limit: u32,
) -> Result<Vec<MeetingHit>, ToolFailure> {
    let note_query = SearchQuery {
        text: text.clone(),
        limit: Some(limit),
    };
    let found = app
        .store
        .search(&SearchQuery {
            text,
            limit: Some(limit.saturating_mul(HITS_PER_MEETING)),
        })
        .await
        .map_err(search_failure)?;
    let mut hits: Vec<MeetingHit> = found
        .into_iter()
        .filter_map(|hit| {
            let meeting = match hit.target {
                SearchTarget::MeetingTitle { id, .. }
                | SearchTarget::Observation {
                    meeting: Some(id), ..
                } => id,
                SearchTarget::Observation { meeting: None, .. } => return None,
            };
            Some(MeetingHit {
                meeting,
                rank: hit.rank,
                snippet: hit.snippet,
            })
        })
        .collect();
    let notes = app
        .library
        .search_notes(&note_query)
        .await
        .map_err(|error| search_failure(StoreError::from(error)))?;
    hits.extend(notes.into_iter().map(|note| MeetingHit {
        meeting: note.meeting,
        rank: note.rank,
        snippet: note.snippet,
    }));
    Ok(hits)
}

fn search_failure(error: StoreError) -> ToolFailure {
    match error {
        StoreError::Unreachable => ToolFailure::Unavailable,
        StoreError::LeaseLost | StoreError::RunTimeOver | StoreError::Internal => {
            ToolFailure::Internal
        }
    }
}
