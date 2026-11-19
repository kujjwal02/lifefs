//! Caption list rows, overlay lines, tiles and the caption language, each logged once it changes.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};

use crate::line::HuddleLine;
use jiff::Timestamp;

use super::buffer::LineBuffer;
use super::{Caption, ListFind, RowSight, Tile};

// A row that grows is one of the last few; earlier rows are final.
const LIVE_ROWS: usize = 3;
const OVERLAY_MEMORY: usize = 40;

#[derive(Debug, Default)]
pub(super) struct Book {
    row_captions: HashMap<String, Caption>,
    row_edits: u64,
    overlay_logged: VecDeque<Caption>,
    overlay_live: Option<LiveOverlay>,
    overlay_lines: u64,
    /// Changes to the live overlay line before it is final.
    overlay_live_edits: u64,
    tiles: BTreeMap<String, Tile>,
    language: Option<String>,
    /// Rows known at a stop or resume. Their text may hold words from both sides of the change,
    /// so they are never logged again, however they grow.
    cut_rows: HashSet<String>,
    rows_since_change: SinceChange,
    overlay_since_change: SinceChange,
}

/// Whether a caption view was read in place since the last stop or resume. A view first read
/// after a change may show lines said before it, during a pause, that the book never saw; they
/// cannot be told apart from new ones, so that first read only marks them seen.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
enum SinceChange {
    #[default]
    ReadInPlace,
    Changed,
}

#[derive(Debug)]
struct LiveOverlay {
    caption: Caption,
    first_seen_at: Timestamp,
    /// A stop or resume came while the line grew, so it holds words from both sides of the
    /// change. It is never logged.
    is_cut: bool,
}

impl Book {
    pub(super) fn caption_lines(&self) -> u64 {
        self.row_captions.len() as u64 + self.overlay_lines
    }

    /// Grows with every new or changed caption line, so one person talking on in one line
    /// still counts as captions arriving.
    pub(super) fn caption_changes(&self) -> u64 {
        self.caption_lines() + self.row_edits + self.overlay_live_edits
    }

    pub(super) fn has_tiles(&self) -> bool {
        !self.tiles.is_empty()
    }

    pub(super) fn tile_names(&self) -> impl Iterator<Item = &str> {
        self.tiles.values().map(|tile| tile.name.as_str())
    }

    pub(super) fn saw_tiles(
        &mut self,
        log: &mut LineBuffer,
        seen: BTreeMap<String, Tile>,
        seen_at: Timestamp,
    ) {
        // Every huddle shows at least the user's own tile. None at all is a window still being
        // built, such as a reopened one, not everyone leaving.
        if seen.is_empty() {
            return;
        }
        for (user_id, tile) in &seen {
            if self.tiles.get(user_id) != Some(tile) {
                log.append(HuddleLine::Tile {
                    seen_at,
                    slack_user_id: user_id.clone(),
                    name: tile.name.clone(),
                    is_self: tile.is_self,
                });
            }
        }
        for user_id in self.tiles.keys() {
            if !seen.contains_key(user_id) {
                log.append(HuddleLine::TileGone {
                    seen_at,
                    slack_user_id: user_id.clone(),
                });
            }
        }
        self.tiles = seen;
    }

    pub(super) fn saw_rows(
        &mut self,
        log: &mut LineBuffer,
        row_ids: &[Option<String>],
        found: Option<ListFind>,
        mut read_row: impl FnMut(usize) -> RowSight,
        seen_at: Timestamp,
    ) {
        let is_list_new = found.is_some();
        // Rows found when the panel comes back were said during the watch.
        let is_backlog = match found {
            Some(ListFind::First) => true,
            Some(ListFind::Again) | None => false,
        };
        // A list found anew after a stop or resume may have been hidden through a pause.
        let is_seen_only = is_list_new && self.rows_since_change == SinceChange::Changed;
        self.rows_since_change = SinceChange::ReadInPlace;
        let live_from = row_ids.len().saturating_sub(LIVE_ROWS);
        for (index, id) in row_ids.iter().enumerate() {
            let Some(id) = id else {
                continue;
            };
            // Rows above the last few are final, except in a panel found again: those grew while
            // it was hidden.
            if !is_list_new && index < live_from && self.row_captions.contains_key(id) {
                continue;
            }
            let caption = match read_row(index) {
                RowSight::Language(language) => {
                    if self.language.as_deref() != Some(language.as_str()) {
                        self.language = Some(language.clone());
                        log.append(HuddleLine::Language { seen_at, language });
                    }
                    continue;
                }
                RowSight::Caption(caption) => caption,
                RowSight::Unreadable => continue,
            };
            let previous = self.row_captions.get(id);
            if previous == Some(&caption) {
                continue;
            }
            if previous.is_some() {
                self.row_edits += 1;
            }
            if is_seen_only {
                self.cut_rows.insert(id.clone());
            }
            if self.cut_rows.contains(id) {
                self.row_captions.insert(id.clone(), caption);
                continue;
            }
            log.append(HuddleLine::Row {
                seen_at,
                row: id.clone(),
                speaker: caption.speaker.clone(),
                text: caption.text.clone(),
                backlog: is_backlog && previous.is_none(),
            });
            self.row_captions.insert(id.clone(), caption);
        }
    }

    // Slack rewrites the newest overlay line while the person talks, sometimes changing earlier
    // words. A line is logged once it is final: when a newer line shows below it, or when the
    // overlay is no longer read.
    pub(super) fn saw_overlay(
        &mut self,
        log: &mut LineBuffer,
        lines: &[Caption],
        seen_at: Timestamp,
    ) {
        let Some((newest, finals)) = lines.split_last() else {
            self.overlay_since_change = SinceChange::ReadInPlace;
            return self.flush_overlay(log);
        };
        if self.overlay_since_change == SinceChange::Changed {
            self.overlay_since_change = SinceChange::ReadInPlace;
            self.see_overlay_unlogged(lines, seen_at);
            return;
        }
        let live = self.overlay_live.take();
        // The live line's speaker got a new final line, so the live line was finished.
        let mut is_live_finished = false;
        for line in finals {
            let is_live_speaker = live
                .as_ref()
                .is_some_and(|live| live.caption.speaker == line.speaker);
            let (line_seen_at, is_cut) = match &live {
                Some(live) if is_live_speaker && !is_live_finished => {
                    (live.first_seen_at, live.is_cut)
                }
                Some(_) | None => (seen_at, false),
            };
            if self.log_overlay(log, line.clone(), line_seen_at, is_cut) && is_live_speaker {
                is_live_finished = true;
            }
        }
        let live = match live {
            Some(mut live) if !is_live_finished && live.caption.speaker == newest.speaker => {
                if live.caption != *newest {
                    self.overlay_live_edits += 1;
                    live.caption = newest.clone();
                }
                live
            }
            previous => {
                // Another speaker took over and the old line never showed as final.
                if let Some(previous) = previous
                    && !is_live_finished
                {
                    self.log_overlay(
                        log,
                        previous.caption,
                        previous.first_seen_at,
                        previous.is_cut,
                    );
                }
                LiveOverlay {
                    caption: newest.clone(),
                    first_seen_at: seen_at,
                    is_cut: false,
                }
            }
        };
        self.overlay_live = Some(live);
    }

    /// Logs the newest overlay line, which no newer line will finish.
    pub(super) fn flush_overlay(&mut self, log: &mut LineBuffer) {
        if let Some(live) = self.overlay_live.take() {
            self.log_overlay(log, live.caption, live.first_seen_at, live.is_cut);
        }
    }

    /// A stop or resume: every line the book knows may hold words from both sides of it, so
    /// none is logged again, and the next first read of each view only marks lines seen.
    pub(super) fn cut_at_capture_change(&mut self) {
        if let Some(live) = &mut self.overlay_live {
            live.is_cut = true;
        }
        self.cut_rows.extend(self.row_captions.keys().cloned());
        self.rows_since_change = SinceChange::Changed;
        self.overlay_since_change = SinceChange::Changed;
    }

    /// Remembers every overlay line on screen as seen, logging none, and keeps the newest as a
    /// cut live line.
    fn see_overlay_unlogged(&mut self, lines: &[Caption], seen_at: Timestamp) {
        let Some((newest, finals)) = lines.split_last() else {
            return;
        };
        for line in finals {
            if !self.overlay_logged.contains(line) {
                self.remember_overlay(line.clone());
            }
        }
        self.overlay_live = Some(LiveOverlay {
            caption: newest.clone(),
            first_seen_at: seen_at,
            is_cut: true,
        });
    }

    pub(super) fn trace_ended(&self) {
        tracing::info!(
            caption.rows = self.row_captions.len(),
            caption.row_edits = self.row_edits,
            caption.overlay_lines = self.overlay_lines,
            "Slack huddle ended"
        );
    }

    /// Returns whether the line was new. Final lines stay on screen for several reads. A cut
    /// line is remembered as seen and not written.
    fn log_overlay(
        &mut self,
        log: &mut LineBuffer,
        caption: Caption,
        seen_at: Timestamp,
        is_cut: bool,
    ) -> bool {
        if self.overlay_logged.contains(&caption) {
            return false;
        }
        if !is_cut {
            log.append(HuddleLine::Overlay {
                seen_at,
                speaker: caption.speaker.clone(),
                text: caption.text.clone(),
            });
            self.overlay_lines += 1;
        }
        self.remember_overlay(caption);
        true
    }

    fn remember_overlay(&mut self, caption: Caption) {
        self.overlay_logged.push_back(caption);
        if self.overlay_logged.len() > OVERLAY_MEMORY {
            self.overlay_logged.pop_front();
        }
    }
}
