//! Evidence a handoff can quote: counts from the server's JSON-lines logs, and job and call
//! states from the database. Every helper prints ids, states, kinds and counts, never content.

use std::collections::BTreeMap;
use std::path::Path;

use serde_json::Value;

use crate::live::Live;

/// The server's log records. Field values come from the telemetry registry, which holds no
/// content; the record body is a fixed message.
pub struct ServerLog {
    records: Vec<Value>,
}

impl ServerLog {
    /// Reads every `*.jsonl` file in `dir`. A line that is not JSON is skipped.
    ///
    /// # Errors
    /// The folder or a file could not be read.
    pub fn read(dir: &Path) -> anyhow::Result<Self> {
        let mut records = Vec::new();
        if !dir.exists() {
            return Ok(Self { records });
        }
        for entry in std::fs::read_dir(dir)? {
            let path = entry?.path();
            if path
                .extension()
                .is_some_and(|extension| extension == "jsonl")
            {
                let text = std::fs::read_to_string(&path)?;
                records.extend(
                    text.lines()
                        .filter_map(|line| serde_json::from_str(line).ok()),
                );
            }
        }
        Ok(Self { records })
    }

    #[must_use]
    pub fn count_at(&self, severity: &str) -> usize {
        self.records
            .iter()
            .filter(|record| field(record, "severity_text") == Some(severity))
            .count()
    }

    /// Counts the values of `field_name` over the records that match every `(field, value)` in
    /// `when`. `body` names the record's message.
    #[must_use]
    pub fn tally(&self, field_name: &str, when: &[(&str, &str)]) -> BTreeMap<String, usize> {
        let mut counts = BTreeMap::new();
        for record in &self.records {
            if when
                .iter()
                .all(|(name, value)| field(record, name) == Some(*value))
                && let Some(value) = field(record, field_name)
            {
                *counts.entry(value.to_owned()).or_insert(0) += 1;
            }
        }
        counts
    }

    #[must_use]
    pub fn summary(&self) -> String {
        format!(
            "{} records, {} ERROR, {} WARN",
            self.records.len(),
            self.count_at("ERROR"),
            self.count_at("WARN")
        )
    }
}

/// A text field of a record: `attributes.<name>` first, then a top-level field.
fn field<'a>(record: &'a Value, name: &str) -> Option<&'a str> {
    record
        .get("attributes")
        .and_then(|attributes| attributes.get(name))
        .or_else(|| record.get(name))
        .and_then(Value::as_str)
}

/// Prints a tally as `value=count` pairs, or `none`.
#[must_use]
pub fn show(counts: &BTreeMap<String, usize>) -> String {
    if counts.is_empty() {
        return "none".to_owned();
    }
    counts
        .iter()
        .map(|(value, count)| format!("{value}={count}"))
        .collect::<Vec<_>>()
        .join(" ")
}

/// One row per job of the meeting: `id kind state revision`.
///
/// # Errors
/// The query failed.
pub async fn jobs_of(live: &Live, meeting: &str) -> anyhow::Result<Vec<String>> {
    live.rows(
        "SELECT id::text, kind::text, state::text, input_revision::text FROM jobs \
         WHERE meeting_id = $1::uuid ORDER BY id",
        &[meeting],
    )
    .await
}

/// The calls a stream fed: `id tail, state, end reason`. The tail is the random end of the
/// UUID v7: its head is the start time, which calls a second apart share.
///
/// # Errors
/// The query failed.
pub async fn calls_of(live: &Live, stream_key: &str) -> anyhow::Result<String> {
    let rows = live
        .rows(
            "SELECT right(c.id::text, 12), c.state::text, coalesce(c.call->>'reason', '') FROM calls c \
             WHERE c.id IN (SELECT call_id FROM call_sessions WHERE stream_key = $1) ORDER BY c.started_at",
            &[stream_key],
        )
        .await?;
    Ok(rows.join(" | "))
}

/// The call transitions of a stream, times in UTC: `HH:MM:SS from->to cause`.
///
/// # Errors
/// The query failed.
pub async fn transitions_of(live: &Live, stream_key: &str) -> anyhow::Result<String> {
    let rows = live
        .rows(
            "SELECT to_char(t.at AT TIME ZONE 'UTC', 'HH24:MI:SS'), t.from_state::text || '->' || t.to_state::text, \
             t.cause::text FROM call_transitions t \
             WHERE t.call_id IN (SELECT call_id FROM call_sessions WHERE stream_key = $1) ORDER BY t.id",
            &[stream_key],
        )
        .await?;
    Ok(rows.join(" | "))
}
