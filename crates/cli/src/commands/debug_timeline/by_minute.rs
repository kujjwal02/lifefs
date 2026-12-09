//! `lifefs debug timeline --by-minute`: one row per minute of the window with the lines logged,
//! the user's speech, both stems' levels, caption lines and the problems the app raised.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::io::Write;

use jiff::Timestamp;
use lifefs_settings::ServerZone;
use serde_json::Value;
use telemetry::parsed::{Entry, Line};

const AUDIO_LEVEL: &str = "capture.audio.level";
const CALL_CAPTIONS: &str = "call.captions";
const CALL_PROBLEM: &str = "call.problem";
const MIC_PEAK_DBFS: &str = "stem.mic_peak_dbfs";
const REMOTE_PEAK_DBFS: &str = "stem.remote_peak_dbfs";
const MIC_IS_SPEAKING: &str = "mic.is_speaking";
const DURATION_MS: &str = "duration_ms";
const CAPTION_COUNT: &str = "call.caption_count";
const PROBLEM_CODE: &str = "error.type";
/// What a level line stands for when it names no length: the audio heartbeat.
const DEFAULT_HEARTBEAT_MS: u64 = 1_000;
/// A minute with more of the user's speech than this and no caption line is flagged.
const SPEECH_FLAG_MS: u64 = 20_000;

#[derive(Default)]
struct Minute {
    first_at: Option<Timestamp>,
    line_count: usize,
    /// `None` when no level line says whether the user spoke.
    speech_ms: Option<u64>,
    mic_peaks_dbfs: Vec<f64>,
    remote_peaks_dbfs: Vec<f64>,
    caption_line_count: usize,
    /// The newest `call.caption_count` of the minute.
    caption_total: Option<u64>,
    problems: Vec<String>,
}

impl Minute {
    fn take(&mut self, line: &Line) {
        self.first_at.get_or_insert(line.at);
        self.line_count += 1;
        let Entry::Log(log) = &line.entry else {
            return;
        };
        match log.event_name() {
            Some(AUDIO_LEVEL) => self.take_level(&log.attributes),
            Some(CALL_CAPTIONS) => {
                self.caption_line_count += 1;
                if let Some(total) = log.attributes.get(CAPTION_COUNT).and_then(Value::as_u64) {
                    self.caption_total = Some(total);
                }
            }
            Some(CALL_PROBLEM) => self.problems.push(
                log.attributes
                    .get(PROBLEM_CODE)
                    .and_then(Value::as_str)
                    .unwrap_or(&log.body)
                    .to_owned(),
            ),
            Some(_) | None => {}
        }
    }

    fn take_level(&mut self, attributes: &serde_json::Map<String, Value>) {
        if let Some(peak) = attributes.get(MIC_PEAK_DBFS).and_then(Value::as_f64) {
            self.mic_peaks_dbfs.push(peak);
        }
        if let Some(peak) = attributes.get(REMOTE_PEAK_DBFS).and_then(Value::as_f64) {
            self.remote_peaks_dbfs.push(peak);
        }
        if let Some(is_speaking) = attributes.get(MIC_IS_SPEAKING).and_then(Value::as_bool) {
            let heartbeat_ms = attributes
                .get(DURATION_MS)
                .and_then(Value::as_u64)
                .unwrap_or(DEFAULT_HEARTBEAT_MS);
            let spoken_ms = self.speech_ms.get_or_insert(0);
            if is_speaking {
                *spoken_ms += heartbeat_ms;
            }
        }
    }
}

/// Writes one row per minute that holds a line. A minute with speech and no caption line is
/// flagged, but only when the window holds a caption line elsewhere: a log with no caption
/// line at all has no caption emitter to blame.
pub(super) fn write_by_minute(
    lines: &[Line],
    zone: &ServerZone,
    mut out: impl Write,
) -> std::io::Result<()> {
    let mut minutes: BTreeMap<i64, Minute> = BTreeMap::new();
    for line in lines {
        minutes
            .entry(line.at.as_second().div_euclid(60))
            .or_default()
            .take(line);
    }
    let is_captioned = minutes.values().any(|minute| minute.caption_line_count > 0);
    for minute in minutes.values() {
        let Some(first_at) = minute.first_at else {
            continue;
        };
        let mut row = format!(
            "{}  lines {:>4}  speech {}  mic {}  remote {} dBFS  captions {}  problems {}",
            zone.shown(first_at, "%Y-%m-%d %H:%M"),
            minute.line_count,
            minute.speech_ms.map_or_else(
                || "-".to_owned(),
                |speech_ms| format!("{} s", speech_ms / 1000)
            ),
            mean_peak_text(&minute.mic_peaks_dbfs),
            mean_peak_text(&minute.remote_peaks_dbfs),
            captions_text(minute),
            if minute.problems.is_empty() {
                "-".to_owned()
            } else {
                minute.problems.join(",")
            },
        );
        let is_speech_unheard = minute
            .speech_ms
            .is_some_and(|speech_ms| speech_ms > SPEECH_FLAG_MS)
            && minute.caption_line_count == 0;
        if is_captioned && is_speech_unheard {
            let _infallible = write!(row, "  FLAG: speech with no caption line");
        }
        writeln!(out, "{row}")?;
    }
    Ok(())
}

fn captions_text(minute: &Minute) -> String {
    match minute.caption_total {
        Some(total) => format!("{} lines, total {total}", minute.caption_line_count),
        None if minute.caption_line_count > 0 => format!("{} lines", minute.caption_line_count),
        None => "-".to_owned(),
    }
}

/// The mean of dBFS peaks, taken over their power: an arithmetic mean of decibels would weigh a
/// quiet second like a loud one.
fn mean_peak_text(peaks_dbfs: &[f64]) -> String {
    if peaks_dbfs.is_empty() {
        return "-".to_owned();
    }
    #[expect(
        clippy::cast_precision_loss,
        reason = "a minute holds a few thousand samples"
    )]
    let count = peaks_dbfs.len() as f64;
    let mean_power = peaks_dbfs
        .iter()
        .map(|peak| 10_f64.powf(peak / 10.0))
        .sum::<f64>()
        / count;
    format!("{:.1}", 10.0 * mean_power.log10())
}
