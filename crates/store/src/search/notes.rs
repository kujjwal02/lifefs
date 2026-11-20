//! Full-text search over the newest revision of each meeting note. An expression GIN index on
//! `note_revisions` serves it, so a note edit needs no index write and a purge that deletes the
//! revisions leaves nothing behind.

use lifefs_core::MeetingId;

use super::{MAX_LIMIT, SearchQuery, terms};
use crate::{Error, Result, Store};

/// A note whose newest revision matched.
#[derive(Debug, Clone, PartialEq)]
pub struct NoteHit {
    pub meeting: MeetingId,
    /// On the same scale as [`super::SearchHit::rank`]. A note word weighs as `B`: more than a
    /// transcript line (`D`), less than a title (`A`).
    pub rank: f32,
    /// Up to 200 characters around the first match.
    pub snippet: String,
}

impl Store {
    /// Ranked note search, best first, with the query rules of [`Store::search`]. Only the
    /// newest revision of a note counts, and a deleted meeting's note is left out.
    ///
    /// # Errors
    /// Returns [`Error::Invalid`] for text over 4096 bytes or 64 terms, or a limit outside 1 to
    /// 200.
    pub async fn search_notes(&self, query: &SearchQuery) -> Result<Vec<NoteHit>> {
        let limit = query.limit.unwrap_or(super::DEFAULT_LIMIT);
        if limit == 0 || limit > MAX_LIMIT {
            return Err(Error::Invalid {
                field: "limit",
                reason: "outside 1 to 200",
            });
        }
        let Some(tsquery) = terms::tsquery(&query.text)? else {
            return Ok(Vec::new());
        };
        // The `@@` test matches the index expression, so Postgres reads the index. A hit in an
        // older revision is dropped by the `max(revision)` test, which the primary key serves.
        let rows = sqlx::query!(
            r#"WITH q AS (SELECT to_tsquery('simple', $1) AS q),
             best AS (
               SELECT n.meeting_id, n.markdown,
                      ts_rank_cd(setweight(to_tsvector('simple', n.markdown), 'B'), q.q) AS rank
               FROM note_revisions n, q
               WHERE to_tsvector('simple', n.markdown) @@ q.q
                 AND n.revision = (
                   SELECT max(newest.revision) FROM note_revisions newest
                   WHERE newest.meeting_id = n.meeting_id)
                 AND NOT EXISTS (
                   SELECT 1 FROM meeting_deletions gone WHERE gone.meeting_id = n.meeting_id)
               ORDER BY rank DESC, n.meeting_id
               LIMIT $2)
             SELECT best.meeting_id AS "meeting_id!", best.rank AS "rank!",
                    ts_headline('simple', best.markdown, q.q, $3) AS "marked!"
             FROM best CROSS JOIN q
             ORDER BY best.rank DESC, best.meeting_id"#,
            tsquery,
            i64::from(limit),
            terms::headline_options(),
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .map(|row| {
                // A note hit carries no offsets: its readers show the snippet as plain text.
                let (snippet, _) = terms::snippet(&row.marked);
                NoteHit {
                    meeting: MeetingId::from_uuid(row.meeting_id),
                    rank: row.rank,
                    snippet,
                }
            })
            .collect())
    }
}
