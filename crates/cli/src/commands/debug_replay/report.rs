//! A replayed call, written as text in the server zone or as JSON lines in UTC.

use std::io::Write;

use jiff::{SignedDuration, Timestamp};
use lifefs_detectors::{CallPhase, CallPlatform, CallSnapshot, TraceKey, Verdict};
use lifefs_settings::ServerZone;
use serde_json::json;

use super::firings::{Firing, FiringKind, LoggedFiring, layer_code};

pub(super) struct CallReport<'a> {
    pub call: &'a TraceKey,
    pub snapshot: &'a CallSnapshot,
    pub firings: &'a [Firing],
    pub logged: &'a [LoggedFiring],
    pub verdict: Option<&'a Verdict>,
    pub bundle_end: Timestamp,
}

pub(super) fn write_text(
    out: &mut impl Write,
    report: &CallReport<'_>,
    zone: &ServerZone,
) -> std::io::Result<()> {
    let clock = |at: Timestamp| zone.shown(at, "%H:%M:%S");
    let snapshot = report.snapshot;
    let platform = match snapshot.platform {
        Some(CallPlatform::Meet) => "Meet",
        Some(CallPlatform::SlackHuddle) => "Slack huddle",
        None => "platform unknown",
    };
    let call_id = snapshot
        .call_id
        .as_ref()
        .map_or("-", lifefs_detectors::CallLogId::as_str);
    writeln!(
        out,
        "call {call_id}  trace {}  {platform}",
        report.call.as_str()
    )?;
    let end = match snapshot.phase {
        CallPhase::Ended { at } => clock(at),
        CallPhase::Open => format!("{} (bundle end)", clock(report.bundle_end)),
    };
    writeln!(
        out,
        "  {} to {end}, {} captions",
        clock(snapshot.opened_at),
        snapshot.caption_count
    )?;
    let mut rows: Vec<(Timestamp, String)> = report
        .firings
        .iter()
        .map(|firing| (firing.at, firing_row(firing, &clock)))
        .collect();
    rows.extend(
        report
            .logged
            .iter()
            .filter(|line| !line.is_matched)
            .map(|line| {
                let row = format!(
                    "  {}  {:<8} {:<28} {:<15} {:<40} logged only",
                    clock(line.at),
                    line.kind.word(),
                    line.problem_code.as_deref().unwrap_or("-"),
                    "",
                    ""
                );
                (line.at, row)
            }),
    );
    rows.sort_by_key(|(at, _)| *at);
    for (_, row) in rows {
        writeln!(out, "{}", row.trim_end())?;
    }
    write_verdict(out, report.verdict, &clock)?;
    writeln!(out)
}

fn firing_row(firing: &Firing, clock: &impl Fn(Timestamp) -> String) -> String {
    let layer = match firing.kind {
        FiringKind::Raised => layer_code(firing.problem.layer()),
        FiringKind::Noticed | FiringKind::Cleared => "",
    };
    let evidence = firing
        .evidence
        .map_or_else(String::new, |(line, at)| format!("{line} {}", clock(at)));
    let logged = if firing.is_logged {
        "logged"
    } else {
        "not logged"
    };
    format!(
        "  {}  {:<8} {:<28} {:<15} {:<40} {logged}",
        clock(firing.at),
        firing.kind.word(),
        firing.problem.code(),
        layer,
        evidence
    )
    .trim_end()
    .to_owned()
}

fn write_verdict(
    out: &mut impl Write,
    verdict: Option<&Verdict>,
    clock: &impl Fn(Timestamp) -> String,
) -> std::io::Result<()> {
    let Some(verdict) = verdict else {
        return writeln!(out, "  failing layer: none");
    };
    writeln!(
        out,
        "  failing layer: {} ({} at {}, {}{})",
        layer_code(verdict.layer),
        verdict.problem.code(),
        clock(verdict.raised_at),
        spoken_duration(verdict.duration),
        if verdict.is_noticed { ", noticed" } else { "" }
    )?;
    for part in &verdict.others {
        writeln!(
            out,
            "  also: {} {} {}",
            layer_code(part.layer),
            part.problem.code(),
            spoken_duration(part.duration)
        )?;
    }
    Ok(())
}

/// "1 min 19 s", "3 h 2 min", "4 s".
fn spoken_duration(duration: SignedDuration) -> String {
    let seconds = duration.as_secs().max(0);
    match (seconds / 3600, seconds % 3600 / 60, seconds % 60) {
        (0, 0, seconds) => format!("{seconds} s"),
        (0, minutes, seconds) => format!("{minutes} min {seconds} s"),
        (hours, minutes, _) => format!("{hours} h {minutes} min"),
    }
}

/// One JSON object per firing, then one per verdict. Times are RFC 3339 in UTC.
pub(super) fn write_json(out: &mut impl Write, report: &CallReport<'_>) -> std::io::Result<()> {
    let trace_id = report.call.as_str();
    for firing in report.firings {
        let object = json!({
            "trace_id": trace_id,
            "at": firing.at.to_string(),
            "kind": firing.kind.word(),
            "problem": firing.problem.code(),
            "layer": layer_code(firing.problem.layer()),
            "evidence": firing.evidence.map(|(line, _)| line),
            "evidence_at": firing.evidence.map(|(_, at)| at.to_string()),
            "is_logged": firing.is_logged,
        });
        writeln!(out, "{object}")?;
    }
    for line in report.logged.iter().filter(|line| !line.is_matched) {
        let object = json!({
            "trace_id": trace_id,
            "at": line.at.to_string(),
            "kind": line.kind.word(),
            "problem": line.problem_code,
            "is_logged_only": true,
        });
        writeln!(out, "{object}")?;
    }
    if let Some(verdict) = report.verdict {
        let object = json!({
            "trace_id": trace_id,
            "verdict": {
                "layer": layer_code(verdict.layer),
                "problem": verdict.problem.code(),
                "raised_at": verdict.raised_at.to_string(),
                "duration_s": verdict.duration.as_secs(),
                "is_noticed": verdict.is_noticed,
            },
        });
        writeln!(out, "{object}")?;
    }
    Ok(())
}
