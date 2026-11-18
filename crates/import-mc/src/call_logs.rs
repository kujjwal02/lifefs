//! Meet logs (`browser-calls/*.jsonl`) and huddle logs (`huddles/*.jsonl`): one raw observation
//! per line. Lines are not parsed (decision 30): the importer reads the envelope time for
//! `observed_at` and the type name for the counts, by the rules of `scripts/mc-counts.ts`.

use std::path::Path;

use jiff::Timestamp;
use serde_json::Value;

use crate::error::ImportError;
use crate::files;
use crate::records::{ImportRecord, ImportedSource, ObservationRecord};
use crate::report::ProblemKind;
use crate::selection::StreamFilter;
use crate::sink::ImportSink;
use crate::writer::Writer;

#[derive(Debug, Clone, Copy)]
pub(crate) enum CallLog {
    Meet,
    Huddle,
}

/// What `mc-counts.ts` reads from a line: its type name, and for Meet whether `seq` is absent.
struct LineType {
    name: String,
    is_missing_seq: bool,
}

impl CallLog {
    const fn folder(self) -> &'static str {
        match self {
            Self::Meet => "browser-calls",
            Self::Huddle => "huddles",
        }
    }

    const fn imported_source(self) -> ImportedSource {
        match self {
            Self::Meet => ImportedSource::Meet,
            Self::Huddle => ImportedSource::SlackHuddle,
        }
    }

    /// `counts.json` section and the names of its per-type and untyped counts.
    const fn count_names(self) -> (&'static str, &'static str, &'static str) {
        match self {
            Self::Meet => ("meet", "lines_by_kind", "lines_without_kind"),
            Self::Huddle => ("huddle", "lines_by_event", "lines_without_event"),
        }
    }

    const fn time_field(self) -> &'static str {
        match self {
            Self::Meet => "received_at",
            Self::Huddle => "seen_at",
        }
    }

    /// Meet: `{seq?: number, event: {kind: string}}`. Huddle schema 1: `{event: string}`, and no
    /// `seq` field at all, so no huddle line misses one.
    fn line_type(self, line: &Value) -> Option<LineType> {
        match self {
            Self::Meet => {
                let seq = line.get("seq");
                if seq.is_some_and(|seq| !seq.is_number()) {
                    return None;
                }
                let kind = line.get("event")?.get("kind")?.as_str()?;
                Some(LineType {
                    name: kind.to_owned(),
                    is_missing_seq: seq.is_none(),
                })
            }
            Self::Huddle => Some(LineType {
                name: line.get("event")?.as_str()?.to_owned(),
                is_missing_seq: false,
            }),
        }
    }
}

pub(crate) async fn import_call_logs<S: ImportSink>(
    writer: &mut Writer<'_, S>,
    data_dir: &Path,
    log: CallLog,
    streams: &StreamFilter,
) -> Result<(), ImportError> {
    let dir = data_dir.join(log.folder());
    let names: Vec<String> = files::file_names_ending(&dir, ".jsonl")
        .await?
        .into_iter()
        .filter(|name| streams.includes(name.trim_end_matches(".jsonl")))
        .collect();
    let (section, _, without_type) = log.count_names();
    writer
        .report
        .count(format!("{section}.log_files"), names.len() as u64);
    writer.report.count(format!("{section}.{without_type}"), 0);
    writer
        .report
        .count(format!("{section}.unparsable_lines"), 0);
    if let CallLog::Meet = log {
        // `.rejoin` files map a tab session to its log while a call runs. Live-only state.
        let rejoins = files::file_names_ending(&dir, ".rejoin").await?;
        writer
            .report
            .count("meet.rejoin_files_skipped", rejoins.len() as u64);
        writer.report.count("meet.lines_without_seq", 0);
    }
    for name in names {
        let text = files::read_text(&dir.join(&name)).await?;
        let stem = name.trim_end_matches(".jsonl");
        let records = log_records(writer, log, stem, &text);
        writer.write(records).await?;
    }
    Ok(())
}

fn log_records<S>(
    writer: &mut Writer<'_, S>,
    log: CallLog,
    stem: &str,
    text: &str,
) -> Vec<ImportRecord> {
    let (section, by_type, without_type) = log.count_names();
    let mut records = Vec::new();
    for (index, raw) in text.split('\n').enumerate() {
        if raw.trim().is_empty() {
            continue;
        }
        let line_no = index + 1;
        let location = || format!("{}/{stem}.jsonl:{line_no}", log.folder());
        let Ok(line) = serde_json::from_str::<Value>(raw) else {
            writer
                .report
                .count(format!("{section}.unparsable_lines"), 1);
            writer.report.problem(location(), ProblemKind::NotJson);
            continue;
        };
        match log.line_type(&line) {
            Some(line_type) => {
                writer
                    .report
                    .count(format!("{section}.{by_type}.{}", line_type.name), 1);
                if line_type.is_missing_seq {
                    writer.report.count("meet.lines_without_seq", 1);
                }
            }
            None => writer.report.count(format!("{section}.{without_type}"), 1),
        }
        let Some(observed_at) = envelope_time(&line, log.time_field()) else {
            let at = log.time_field().to_owned();
            writer
                .report
                .problem(location(), ProblemKind::UnexpectedShape { at });
            continue;
        };
        records.push(ImportRecord::Observation(ObservationRecord::new(
            log.imported_source(),
            format!("{stem}:{line_no}"),
            stem.to_owned(),
            observed_at,
            raw.to_owned(),
        )));
    }
    records
}

fn envelope_time(line: &Value, field: &str) -> Option<Timestamp> {
    line.get(field)?.as_str()?.parse().ok()
}
