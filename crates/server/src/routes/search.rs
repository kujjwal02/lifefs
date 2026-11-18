//! `GET /search`: full-text search over observations and meeting titles (decision 31).

use axum::Json;
use axum::extract::rejection::QueryRejection;
use axum::extract::{Query, State};
use jiff::Timestamp;
use lifefs_core::{MeetingId, ObservationId, SourceKind};
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};

use super::source_kind_schema;
use crate::api_error::{ApiError, ErrorCode};
use crate::app::AppState;
use crate::guard::store_failure;
use crate::store_port::{SearchHit, SearchQuery, SearchTarget};

const MAX_QUERY_CHARS: usize = 256;
const DEFAULT_LIMIT: u16 = 20;
const MAX_LIMIT: u16 = 100;

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct SearchParams {
    /// Words, `"a phrase"` or `prefix*`, 1 to 256 characters. Every term must match.
    pub q: String,
    /// Most hits to return, 1 to 100. Default 20.
    pub limit: Option<u16>,
}

/// What a hit matched.
#[derive(Debug, Clone, Serialize, ToSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SearchTargetView {
    Observation {
        #[schema(value_type = String, format = Uuid)]
        observation_id: ObservationId,
        #[schema(schema_with = source_kind_schema)]
        source: SourceKind,
        external_id: String,
        stream_key: String,
        observed_at: Timestamp,
        /// The meeting fed by the observation's stream, once one exists.
        #[schema(value_type = Option<String>, format = Uuid)]
        meeting_id: Option<MeetingId>,
    },
    MeetingTitle {
        #[schema(value_type = String, format = Uuid)]
        meeting_id: MeetingId,
        started_at: Timestamp,
    },
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct SearchHitView {
    pub target: SearchTargetView,
    pub rank: f32,
    /// Up to 200 characters around the first match.
    pub snippet: String,
    /// Matches in `snippet` as `[start, end)` Unicode scalar offsets.
    pub highlights: Vec<[u32; 2]>,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct SearchResults {
    pub hits: Vec<SearchHitView>,
}

/// Search observations and meeting titles, best first. Agent-read tokens open it.
#[utoipa::path(
    get,
    path = "/search",
    tag = "search",
    security(("bearer" = [])),
    params(SearchParams),
    responses(
        (status = 200, description = "Hits, best first", body = SearchResults),
        (status = 401, description = "No token, or an unknown one", body = ApiError),
        (status = 403, description = "The token has no read scope", body = ApiError),
        (status = 422, description = "A parameter is invalid", body = ApiError),
        (status = 503, description = "The database cannot be reached", body = ApiError),
    )
)]
pub async fn search(
    State(app): State<AppState>,
    query: Result<Query<SearchParams>, QueryRejection>,
) -> Result<Json<SearchResults>, ApiError> {
    let Query(params) = query
        .map_err(|rejection| ApiError::new(ErrorCode::InvalidParams, rejection.body_text()))?;
    let text = params.q.trim();
    let char_count = text.chars().count();
    if char_count == 0 || char_count > MAX_QUERY_CHARS {
        return Err(ApiError::new(
            ErrorCode::InvalidParams,
            format!("q must be 1 to {MAX_QUERY_CHARS} characters."),
        ));
    }
    let limit = params.limit.unwrap_or(DEFAULT_LIMIT);
    if !(1..=MAX_LIMIT).contains(&limit) {
        return Err(ApiError::new(
            ErrorCode::InvalidParams,
            format!("limit must be 1 to {MAX_LIMIT}."),
        ));
    }
    let query = SearchQuery {
        text: text.to_owned(),
        limit: Some(u32::from(limit)),
    };
    let hits = app.store.search(&query).await.map_err(store_failure)?;
    Ok(Json(SearchResults {
        hits: hits.into_iter().map(hit_view).collect(),
    }))
}

fn hit_view(hit: SearchHit) -> SearchHitView {
    let target = match hit.target {
        SearchTarget::Observation {
            id,
            source_kind,
            external_id,
            stream_key,
            observed_at,
            meeting,
        } => SearchTargetView::Observation {
            observation_id: id,
            source: source_kind,
            external_id,
            stream_key,
            observed_at,
            meeting_id: meeting,
        },
        SearchTarget::MeetingTitle { id, started_at } => SearchTargetView::MeetingTitle {
            meeting_id: id,
            started_at,
        },
    };
    SearchHitView {
        target,
        rank: hit.rank,
        snippet: hit.snippet,
        highlights: hit.highlights,
    }
}
