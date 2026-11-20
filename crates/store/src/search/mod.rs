//! Full-text search over observations and meeting titles (decision 31): generated `tsvector`,
//! GIN index, `ts_rank_cd` order and `ts_headline` snippets, with mrec's query rules.

mod terms;

use jiff::Timestamp;
use lifefs_core::{MeetingId, ObservationId, SourceKind};
use time::OffsetDateTime;
use uuid::Uuid;

use crate::{Error, Result, Store, clock};

const DEFAULT_LIMIT: u32 = 50;
const MAX_LIMIT: u32 = 200;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchQuery {
    /// Words, `"a phrase"` or `prefix*`. All must match.
    pub text: String,
    /// Most hits, 1 to 200. Default 50.
    pub limit: Option<u32>,
}

/// What a hit matched.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SearchTarget {
    MeetingTitle {
        id: MeetingId,
        started_at: Timestamp,
    },
    Observation {
        id: ObservationId,
        source_kind: SourceKind,
        external_id: String,
        stream_key: String,
        observed_at: Timestamp,
        /// The meeting fed by the observation's stream, once one exists.
        meeting: Option<MeetingId>,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct SearchHit {
    pub target: SearchTarget,
    pub rank: f32,
    /// Up to 200 characters around the first match.
    pub snippet: String,
    /// Matches in `snippet` as `[start, end)` Unicode scalar offsets.
    pub highlights: Vec<[u32; 2]>,
}

impl Store {
    /// Ranked search, best first. Text with no letters or digits finds nothing.
    ///
    /// # Errors
    /// Returns [`Error::Invalid`] for text over 4096 bytes or 64 terms, or a limit outside 1 to
    /// 200.
    pub async fn search(&self, query: &SearchQuery) -> Result<Vec<SearchHit>> {
        let limit = query.limit.unwrap_or(DEFAULT_LIMIT);
        if limit == 0 || limit > MAX_LIMIT {
            return Err(Error::Invalid {
                field: "limit",
                reason: "outside 1 to 200",
            });
        }
        let Some(tsquery) = terms::tsquery(&query.text)? else {
            return Ok(Vec::new());
        };
        let headline_options = format!(
            "StartSel=\"{}\", StopSel=\"{}\", HighlightAll=true",
            terms::HIT_START,
            terms::HIT_END,
        );
        // Rank and limit first, so `ts_headline` runs on the returned rows only. A deleted
        // meeting's title and lines are left out before the limit, so they never fill a page.
        let rows = sqlx::query_as!(
            SearchRow,
            r#"WITH q AS (SELECT to_tsquery('simple', $1) AS q),
               best AS (
                 SELECT d.id, ts_rank_cd(d.tsv, q.q) AS rank
                 FROM search_documents d, q
                 WHERE d.tsv @@ q.q
                   AND NOT EXISTS (
                     SELECT 1 FROM meeting_deletions gone WHERE gone.meeting_id = d.meeting_id)
                   AND NOT EXISTS (
                     SELECT 1 FROM meeting_deletion_observations hidden
                     WHERE hidden.observation_id = d.observation_id)
                 ORDER BY rank DESC, d.id
                 LIMIT $2)
               SELECT best.rank AS "rank!",
                      ts_headline('simple', d.body, q.q, $3) AS "marked!",
                      d.meeting_id AS "title_meeting?",
                      t.started_at AS "title_started_at?",
                      o.id AS "observation_id?",
                      o.source_kind AS "source_kind?",
                      o.external_id AS "external_id?",
                      o.stream_key AS "stream_key?",
                      o.observed_at AS "observed_at?",
                      m.id AS "observation_meeting?"
               FROM best
               JOIN search_documents d ON d.id = best.id
               CROSS JOIN q
               LEFT JOIN meetings t ON t.id = d.meeting_id
               LEFT JOIN observations o ON o.id = d.observation_id
               LEFT JOIN meetings m ON m.source_id = o.source_id AND m.stream_key = o.stream_key
               ORDER BY best.rank DESC, best.id"#,
            tsquery,
            i64::from(limit),
            headline_options,
        )
        .fetch_all(&self.pool)
        .await?;
        rows.into_iter().map(hit).collect()
    }
}

/// One row of the search query. The `?` and `!` column names set nullability.
struct SearchRow {
    rank: f32,
    marked: String,
    title_meeting: Option<Uuid>,
    title_started_at: Option<OffsetDateTime>,
    observation_id: Option<Uuid>,
    source_kind: Option<String>,
    external_id: Option<String>,
    stream_key: Option<String>,
    observed_at: Option<OffsetDateTime>,
    observation_meeting: Option<Uuid>,
}

fn hit(row: SearchRow) -> Result<SearchHit> {
    let target = match (row.title_meeting, row.observation_id) {
        (Some(meeting), None) => SearchTarget::MeetingTitle {
            id: MeetingId::from_uuid(meeting),
            started_at: clock::from_db(
                required(row.title_started_at, "started_at")?,
                "started_at",
            )?,
        },
        (None, Some(id)) => SearchTarget::Observation {
            id: ObservationId::from_uuid(id),
            source_kind: required(row.source_kind, "source_kind")?.parse()?,
            external_id: required(row.external_id, "external_id")?,
            stream_key: required(row.stream_key, "stream_key")?,
            observed_at: clock::from_db(required(row.observed_at, "observed_at")?, "observed_at")?,
            meeting: row.observation_meeting.map(MeetingId::from_uuid),
        },
        (Some(_), Some(_)) | (None, None) => {
            return Err(Error::Corrupt {
                field: "search document target",
            });
        }
    };
    let (snippet, highlights) = terms::snippet(&row.marked);
    Ok(SearchHit {
        target,
        rank: row.rank,
        snippet,
        highlights,
    })
}

fn required<T>(value: Option<T>, field: &'static str) -> Result<T> {
    value.ok_or(Error::Corrupt { field })
}
