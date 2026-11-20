//! Folds rows, overlays, tiles and health lines into the transcript's lines and attendees.

use std::collections::BTreeMap;

use jiff::{SignedDuration, Timestamp};
use lifefs_core::{Attendee, HuddleHealth, Segment};

use crate::line::HuddleLine;

// An overlay line repeats a panel row when the same person said it near the row's time. Slack
// keeps filling the panel while it is hidden, and the watcher reads those rows when the panel
// comes back, up to about 2 minutes after the overlay showed the words.
const OVERLAY_BEFORE_ROW: SignedDuration = SignedDuration::from_mins(3);
const OVERLAY_AFTER_ROW: SignedDuration = SignedDuration::from_secs(30);

pub(crate) struct CaptionRow {
    first_seen_at: Timestamp,
    last_seen_at: Timestamp,
    speaker: String,
    text: String,
    is_backlog: bool,
    is_overlay: bool,
}

pub(crate) struct OverlayLine {
    seen_at: Timestamp,
    speaker: String,
    text: String,
}

pub(crate) struct Collected {
    pub(crate) rows: Vec<CaptionRow>,
    pub(crate) overlays: Vec<OverlayLine>,
    pub(crate) attendees: Vec<Attendee>,
    pub(crate) worst_health: HuddleHealth,
    pub(crate) language: Option<String>,
    pub(crate) later_layout_profile: Option<String>,
    /// The channel of the last stored `titled` line.
    pub(crate) later_channel: Option<String>,
    /// The workspace of the last stored `titled` line that named one.
    pub(crate) later_workspace: Option<String>,
}

pub(crate) fn collect(lines: &[HuddleLine]) -> Collected {
    let mut collector = Collector::default();
    for line in lines {
        match line {
            HuddleLine::Row {
                seen_at,
                row,
                speaker,
                text,
                backlog,
            } => collector.add_row(row, *seen_at, speaker, text, *backlog),
            HuddleLine::Overlay {
                seen_at,
                speaker,
                text,
            } => collector.collected.overlays.push(OverlayLine {
                seen_at: *seen_at,
                speaker: speaker.clone(),
                text: text.clone(),
            }),
            HuddleLine::Tile {
                slack_user_id,
                name,
                is_self,
                ..
            } => collector.add_tile(slack_user_id, name, *is_self),
            HuddleLine::Health { state, .. } => {
                let collected = &mut collector.collected;
                collected.worst_health = collected.worst_health.max(*state);
            }
            HuddleLine::Language { language, .. } => {
                collector.collected.language = Some(language.clone());
            }
            HuddleLine::LayoutProfile { layout_profile, .. } => {
                collector.collected.later_layout_profile = Some(layout_profile.clone());
            }
            HuddleLine::Titled {
                channel, workspace, ..
            } => {
                collector.collected.later_channel = Some(channel.clone());
                if workspace.is_some() {
                    collector.collected.later_workspace.clone_from(workspace);
                }
            }
            HuddleLine::Started { .. }
            | HuddleLine::TileGone { .. }
            | HuddleLine::CaptionsTabPressed { .. }
            | HuddleLine::RecordingStopped { .. }
            | HuddleLine::RecordingResumed { .. }
            | HuddleLine::Heartbeat { .. }
            | HuddleLine::Ended { .. } => {}
        }
    }
    collector.collected
}

struct Collector<'a> {
    collected: Collected,
    row_index: BTreeMap<&'a str, usize>,
    /// Backlog rows come first. One after a live row was flagged by mistake, and its time is
    /// close enough to keep.
    has_live_row: bool,
}

impl Default for Collector<'_> {
    fn default() -> Self {
        Self {
            collected: Collected {
                rows: Vec::new(),
                overlays: Vec::new(),
                attendees: Vec::new(),
                worst_health: HuddleHealth::Healthy,
                language: None,
                later_layout_profile: None,
                later_channel: None,
                later_workspace: None,
            },
            row_index: BTreeMap::new(),
            has_live_row: false,
        }
    }
}

impl<'a> Collector<'a> {
    fn add_row(
        &mut self,
        row: &'a str,
        seen_at: Timestamp,
        speaker: &str,
        text: &str,
        backlog: bool,
    ) {
        let known = self
            .row_index
            .get(row)
            .and_then(|&index| self.collected.rows.get_mut(index));
        if let Some(known) = known {
            speaker.clone_into(&mut known.speaker);
            text.clone_into(&mut known.text);
            known.last_seen_at = seen_at;
        } else {
            self.has_live_row |= !backlog;
            self.row_index.insert(row, self.collected.rows.len());
            self.collected.rows.push(CaptionRow {
                first_seen_at: seen_at,
                last_seen_at: seen_at,
                speaker: speaker.to_owned(),
                text: text.to_owned(),
                is_backlog: backlog && !self.has_live_row,
                is_overlay: false,
            });
        }
    }

    fn add_tile(&mut self, slack_user_id: &str, name: &str, is_self: bool) {
        let is_known = self
            .collected
            .attendees
            .iter()
            .any(|known| known.platform_id.as_deref() == Some(slack_user_id));
        if !is_known {
            self.collected.attendees.push(Attendee {
                name: name.to_owned(),
                is_self,
                platform_id: Some(slack_user_id.to_owned()),
            });
        }
    }
}

// Overlay lines fill gaps while the panel was hidden; the rest repeat part of a panel row, since
// a row holds a whole speaker turn. The newest overlay line grows in place like a row, so a longer
// version replaces the shorter.
pub(crate) fn merge_overlays(
    mut rows: Vec<CaptionRow>,
    overlays: Vec<OverlayLine>,
) -> Vec<CaptionRow> {
    for overlay in overlays {
        let text_key = normalised(&overlay.text);
        let repeats_row = rows.iter().any(|row| {
            !row.is_overlay
                && row.speaker == overlay.speaker
                && overlay.seen_at >= row.first_seen_at - OVERLAY_BEFORE_ROW
                && overlay.seen_at <= row.last_seen_at + OVERLAY_AFTER_ROW
                && has_words(&normalised(&row.text), &text_key)
        });
        if repeats_row {
            continue;
        }
        let grown = rows.iter_mut().rev().find(|row| {
            row.is_overlay
                && row.speaker == overlay.speaker
                && overlay.seen_at.duration_since(row.last_seen_at).abs() <= OVERLAY_AFTER_ROW
                && text_key.starts_with(&normalised(&row.text))
        });
        if let Some(row) = grown {
            row.text = overlay.text;
            row.last_seen_at = overlay.seen_at;
        } else {
            rows.push(CaptionRow {
                first_seen_at: overlay.seen_at,
                last_seen_at: overlay.seen_at,
                speaker: overlay.speaker,
                text: overlay.text,
                is_backlog: false,
                is_overlay: true,
            });
        }
    }
    rows.retain(|row| !row.text.trim().is_empty());
    rows.sort_by_key(|row| (!row.is_backlog, row.first_seen_at));
    rows
}

pub(crate) fn segments(
    rows: Vec<CaptionRow>,
    started_at: Timestamp,
    ended_at: Timestamp,
) -> Vec<Segment> {
    let offset_s = |at: Timestamp| {
        at.duration_since(started_at)
            .max(SignedDuration::ZERO)
            .as_secs_f64()
    };
    // Backlog rows share the time the watch attached. They are spread evenly before the first
    // live row, so they keep their order.
    let backlog_count = rows.iter().filter(|row| row.is_backlog).count();
    let first_live_s = rows
        .iter()
        .find(|row| !row.is_backlog)
        .map_or_else(|| offset_s(ended_at), |row| offset_s(row.first_seen_at));
    #[expect(clippy::cast_precision_loss, reason = "a huddle has few rows")]
    let backlog_step_s = first_live_s / (backlog_count.max(1) as f64);
    #[expect(clippy::cast_precision_loss, reason = "a huddle has few rows")]
    let starts_s: Vec<f64> = rows
        .iter()
        .enumerate()
        .map(|(index, row)| {
            if row.is_backlog {
                index as f64 * backlog_step_s
            } else {
                offset_s(row.first_seen_at)
            }
        })
        .collect();
    let call_length_s = offset_s(ended_at);
    let next_starts_s = starts_s.iter().skip(1).copied().chain(Some(call_length_s));
    rows.into_iter()
        .zip(starts_s.iter().copied().zip(next_starts_s))
        .map(|(row, (start_s, next_start_s))| Segment {
            start_s,
            end_s: next_start_s.max(start_s),
            speaker: row.speaker,
            text: row.text,
            speaker_number: None,
        })
        .collect()
}

/// Whether `words` shows in `text` as whole words. Both are normalised.
fn has_words(text: &str, words: &str) -> bool {
    !words.is_empty() && format!(" {text} ").contains(&format!(" {words} "))
}

fn normalised(text: &str) -> String {
    text.chars()
        .filter(|character| character.is_alphanumeric() || character.is_whitespace())
        .flat_map(char::to_lowercase)
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}
