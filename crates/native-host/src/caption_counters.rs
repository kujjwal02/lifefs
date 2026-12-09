//! The Meet tab's caption channel counters, once a second, as metric rows in the call's
//! `metrics.jsonl`. The host builds each point from typed fields, so no page text can reach a
//! point key or value. A frame the tab cannot back with a channel label from the closed list is
//! skipped whole.
//! Behaviour from meeting-capture `crates/app/src/meet_telemetry.rs:66-80,330-366` and
//! `crates/app/src/call_metrics.rs:151-191` at 9ea7e3a.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use jiff::Timestamp;
use serde::Deserialize;
use serde_json::Value;
use telemetry::metrics::{MetricsScope, RowPoints};

use crate::caption_events::TelemetryFrame;

/// The rows cover one second each: the tab posts once a second.
const ROW_INTERVAL_MS: u32 = 1_000;
/// A scope no row used for this long is closed. The tab posts every second while its call is
/// live, so a gap this long means the call is over.
const SCOPE_IDLE: Duration = Duration::from_secs(120);
/// The desktop's dump folder under the data folder, `AppDirs::crash_dumps`. Each call's rows go
/// in its log id's folder there, next to its recorder dumps.
const DUMPS_FOLDER: &str = "dumps";

/// One caption channel's cumulative counts since `started_at`.
#[derive(Deserialize)]
struct ChannelCounts {
    label: ChannelLabel,
    id: u16,
    /// The page hook's count of caption channels, so a rejoin's channel with the same label and
    /// id has points of its own.
    serial: u32,
    is_own: bool,
    started_at: Timestamp,
    raw: u64,
    parsed: u64,
    control: u64,
    rejected: u64,
    acks: u64,
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
enum ChannelLabel {
    Captions,
    CaptionsV2,
}

impl ChannelLabel {
    fn as_str(self) -> &'static str {
        match self {
            Self::Captions => "captions",
            Self::CaptionsV2 => "captions_v2",
        }
    }
}

/// The open scope of each call this port writes rows for.
pub(crate) struct CaptionCounters {
    dumps: PathBuf,
    scopes: Vec<CallScope>,
    skipped_frame: SkipWarning,
}

/// Whether this port logged a skipped frame. Only the first is: a broken or forged page sends
/// one a second.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SkipWarning {
    NotLogged,
    Logged,
}

struct CallScope {
    log_id: String,
    scope: Arc<MetricsScope>,
    used_at: Instant,
}

impl CaptionCounters {
    pub(crate) fn new(data_dir: &Path) -> Self {
        Self {
            dumps: data_dir.join(DUMPS_FOLDER),
            scopes: Vec::new(),
            skipped_frame: SkipWarning::NotLogged,
        }
    }

    /// Writes the frame's channel counters into the rows of the call `log_id`. The caller has
    /// checked the frame's session and layout.
    pub(crate) fn take(&mut self, frame: &TelemetryFrame, log_id: &str) {
        if frame.channels.is_empty() {
            return;
        }
        let Ok(at) = frame.at.parse::<Timestamp>() else {
            self.note_skipped();
            return;
        };
        let channels: Result<Vec<ChannelCounts>, _> = frame
            .channels
            .iter()
            .cloned()
            .map(serde_json::from_value)
            .collect();
        let Ok(channels) = channels else {
            self.note_skipped();
            return;
        };
        self.scope(log_id)
            .write_meet_extension_row(at, &channel_points(&channels));
    }

    fn note_skipped(&mut self) {
        if self.skipped_frame == SkipWarning::NotLogged {
            tracing::warn!(
                error.kind = "native_host.caption_counters_invalid",
                "skipped caption channel counters that are not valid; later ones are not logged"
            );
        }
        self.skipped_frame = SkipWarning::Logged;
    }

    fn scope(&mut self, log_id: &str) -> Arc<MetricsScope> {
        let now = Instant::now();
        // A rows-only scope has no sampler, so dropping one writes nothing.
        self.scopes
            .retain(|open| now.duration_since(open.used_at) < SCOPE_IDLE);
        if let Some(open) = self.scopes.iter_mut().find(|open| open.log_id == log_id) {
            open.used_at = now;
            return Arc::clone(&open.scope);
        }
        let scope = Arc::new(MetricsScope::open_rows(
            &self.dumps.join(log_id),
            log_id,
            ROW_INTERVAL_MS,
        ));
        self.scopes.push(CallScope {
            log_id: log_id.to_owned(),
            scope: Arc::clone(&scope),
            used_at: now,
        });
        scope
    }
}

/// The row of every channel's counters: frames by kind, and acks.
fn channel_points(channels: &[ChannelCounts]) -> RowPoints {
    let mut points = RowPoints::default();
    for channel in channels {
        let attributes = [
            (
                "meet.caption.channel.label",
                Value::from(channel.label.as_str()),
            ),
            ("meet.caption.channel.id", Value::from(channel.id)),
            ("meet.caption.channel.serial", Value::from(channel.serial)),
            ("meet.caption.channel.is_own", Value::from(channel.is_own)),
        ];
        let frame_counts = [
            ("raw", channel.raw),
            ("parsed", channel.parsed),
            ("control", channel.control),
            ("rejected", channel.rejected),
        ];
        for (kind, total) in frame_counts {
            let mut frame_attributes = attributes.to_vec();
            frame_attributes.push(("meet.caption.frame.kind", Value::from(kind)));
            points.counter(
                "meet.captions.frames",
                "{frame}",
                &frame_attributes,
                total,
                channel.started_at,
            );
        }
        points.counter(
            "meet.captions.acks",
            "{ack}",
            &attributes,
            channel.acks,
            channel.started_at,
        );
    }
    points
}
