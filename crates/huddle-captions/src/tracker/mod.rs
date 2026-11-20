//! The OS-free half of a huddle: caption bookkeeping, the caption panel's state and the health
//! verdict. An OS reader turns what it sees into the plain observations here and passes the time
//! in. The tracker collects the lines to send and returns health changes for the watcher to report.

mod buffer;
mod captions;
mod health;
mod panel;

use std::collections::BTreeMap;
use std::rc::Rc;
use std::time::{Duration, Instant};

use self::buffer::LineBuffer;
pub(crate) use self::health::HealthChange;
use crate::Capture;
use crate::line::{self as huddle_line, Channel, HuddleEndCause, HuddleLine};
use crate::profile::LayoutProfile;
use crate::state::HuddleId;
use jiff::Timestamp;

/// The server ends a call after 5 min with no line, so a quiet huddle needs a line more often.
const HEARTBEAT_INTERVAL: Duration = Duration::from_secs(60);

/// One reading of the clock, so every check in a step sees the same time.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Moment {
    /// For waits and timers.
    pub(crate) instant: Instant,
    /// For the log.
    pub(crate) seen_at: Timestamp,
}

impl Moment {
    pub(crate) fn now() -> Self {
        Self {
            instant: Instant::now(),
            seen_at: Timestamp::now(),
        }
    }
}

/// How the caption list was found. Each level down survives more Slack changes and trusts the
/// result less.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ListMatch {
    /// Role and accessibility description, which Slack keeps for screen readers.
    Semantic,
    /// The row classes.
    Class,
    /// A list whose rows start with a participant's name.
    Structure,
}

#[derive(Debug, Clone, Copy)]
enum ListFind {
    /// The first time in this huddle: the rows predate the watch.
    First,
    /// After the panel was hidden.
    Again,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Caption {
    pub(crate) speaker: String,
    pub(crate) text: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Tile {
    pub(crate) name: String,
    pub(crate) is_self: bool,
}

/// What one row of the caption list says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum RowSight {
    /// The header row that names the caption language.
    Language(String),
    Caption(Caption),
    /// A row without both a speaker and a text, such as one still being built.
    Unreadable,
}

/// What one walk of the huddle window found.
#[derive(Debug, Clone, Copy)]
pub(crate) struct WindowSight {
    /// `None` while the caption panel is hidden.
    pub(crate) list: Option<ListMatch>,
    /// Slack answered the last list or window read; the judge's settle time absorbs short runs.
    pub(crate) is_slack_answering: bool,
    pub(crate) has_overlay: bool,
}

/// A huddle window's title, "<channel> - <workspace> - Slack", and its parts.
pub(crate) struct WindowTitle {
    pub(crate) title: String,
    pub(crate) channel: String,
    pub(crate) workspace: String,
}

/// Whether the huddle's real title went to the server. A title names people, so it waits for
/// capture to be recording.
enum TitleSend {
    Sent,
    Withheld(WindowTitle),
}

pub(crate) struct HuddleTracker {
    huddle_id: HuddleId,
    buffer: LineBuffer,
    slack_version: String,
    profile: Option<Rc<LayoutProfile>>,
    panel: panel::Panel,
    book: captions::Book,
    /// The list was found since the last row read, so every row is read, not just the last few.
    unread_list: Option<ListFind>,
    judge: health::Judge,
    heartbeat_due_at: Instant,
    title: TitleSend,
}

impl HuddleTracker {
    /// Begins tracking a huddle. A new huddle gets its `started` line; a resumed one gets none.
    pub(crate) fn start(
        huddle_id: HuddleId,
        is_resumed: bool,
        moment: Moment,
        slack_version: String,
        profile: Option<Rc<LayoutProfile>>,
        window_title: WindowTitle,
        capture: Capture,
    ) -> Self {
        let mut buffer = LineBuffer::new(capture);
        let is_titled_at_start = !is_resumed && buffer.is_recording();
        if !is_resumed {
            let (title, channel, workspace) = if is_titled_at_start {
                (
                    Some(window_title.title.clone()),
                    Channel::from(Some(window_title.channel.clone())),
                    Some(window_title.workspace.clone()),
                )
            } else {
                (None, Channel::Withheld, None)
            };
            buffer.append(HuddleLine::Started {
                schema: huddle_line::SCHEMA,
                seen_at: moment.seen_at,
                slack_version: slack_version.clone(),
                layout_profile: profile_id(profile.as_deref()).to_owned(),
                window_title: title,
                channel,
                workspace,
            });
        }
        let mut tracker = Self {
            huddle_id,
            buffer,
            slack_version,
            profile,
            panel: panel::Panel::default(),
            book: captions::Book::default(),
            unread_list: None,
            judge: health::Judge::new(moment.instant),
            heartbeat_due_at: moment.instant + HEARTBEAT_INTERVAL,
            title: if is_titled_at_start {
                TitleSend::Sent
            } else {
                TitleSend::Withheld(window_title)
            },
        };
        // A resumed huddle may have started withheld in the earlier run; a repeat is harmless.
        tracker.send_withheld_title(moment.seen_at);
        tracker
    }

    /// Adds the `titled` line once capture is recording and the title is still withheld.
    fn send_withheld_title(&mut self, seen_at: Timestamp) {
        if !self.buffer.is_recording() {
            return;
        }
        if let TitleSend::Withheld(title) = std::mem::replace(&mut self.title, TitleSend::Sent) {
            self.buffer.append(HuddleLine::Titled {
                seen_at,
                window_title: title.title,
                channel: title.channel,
                workspace: Some(title.workspace),
            });
        }
    }

    /// Whether the title still waits for capture to record, so the window's current title matters.
    pub(crate) fn is_title_withheld(&self) -> bool {
        match self.title {
            TitleSend::Withheld(_) => true,
            TitleSend::Sent => false,
        }
    }

    /// Keeps the window's current title for the `titled` line: a DM huddle's title changes as
    /// people join, and the title sent at the resume names the huddle as it is then.
    pub(crate) fn note_window_title(&mut self, window_title: WindowTitle) {
        if let TitleSend::Withheld(held) = &mut self.title {
            *held = window_title;
        }
    }

    pub(crate) fn huddle_id(&self) -> &HuddleId {
        &self.huddle_id
    }

    /// The lines produced since the last call, oldest first.
    pub(crate) fn take_lines(&mut self) -> Vec<HuddleLine> {
        self.buffer.take()
    }

    pub(crate) fn set_capture(&mut self, capture: Capture, seen_at: Timestamp) {
        if self.buffer.set_capture(capture, seen_at) {
            self.book.cut_at_capture_change();
        }
        self.send_withheld_title(seen_at);
    }

    /// Adds a `heartbeat` line when one is due, in every capture state.
    pub(crate) fn beat(&mut self, moment: Moment) {
        if moment.instant < self.heartbeat_due_at {
            return;
        }
        self.heartbeat_due_at = moment.instant + HEARTBEAT_INTERVAL;
        self.buffer.append(HuddleLine::Heartbeat {
            seen_at: moment.seen_at,
        });
    }

    pub(crate) fn profile(&self) -> Option<Rc<LayoutProfile>> {
        self.profile.clone()
    }

    pub(crate) fn layout_profile_id(&self) -> &str {
        profile_id(self.profile.as_deref())
    }

    /// A layout profile matched. The first match after the start is logged; the tracker keeps
    /// that one. A late match means the window's tree was still being built at the start.
    pub(crate) fn saw_profile(&mut self, profile: Rc<LayoutProfile>, seen_at: Timestamp) {
        if self.profile.is_some() {
            return;
        }
        tracing::info!(
            slack.layout_profile = profile.id,
            "Slack huddle layout matched"
        );
        self.buffer.append(HuddleLine::LayoutProfile {
            seen_at,
            layout_profile: profile.id.clone(),
        });
        self.profile = Some(profile);
    }

    /// Takes the participant tiles by Slack user id.
    /// While stopped or paused the tiles are not taken, so the resume sends what changed.
    pub(crate) fn saw_tiles(&mut self, tiles: BTreeMap<String, Tile>, seen_at: Timestamp) {
        if !self.buffer.is_recording() {
            return;
        }
        self.book.saw_tiles(&mut self.buffer, tiles, seen_at);
    }

    /// Caption rows and overlay lines logged so far.
    pub(crate) fn caption_lines(&self) -> u64 {
        self.book.caption_lines()
    }

    /// A count that grows with every new or changed caption line.
    pub(crate) fn caption_changes(&self) -> u64 {
        self.book.caption_changes()
    }

    pub(crate) fn tile_names(&self) -> impl Iterator<Item = &str> {
        self.book.tile_names()
    }

    /// The caption list showed, so the next row read covers every row.
    pub(crate) fn list_found(&mut self) {
        self.unread_list = Some(self.panel.found());
    }

    /// The caption list is gone: the panel was hidden or the window closed.
    pub(crate) fn list_lost(&mut self, now: Instant) {
        self.panel.lost(now);
    }

    /// Takes the next press turn when one is due, and returns whether it did. After the panel
    /// was shown, taking a turn restarts the wait, so the next turn comes one wait later.
    pub(crate) fn claim_press_turn(&mut self, now: Instant) -> bool {
        self.panel.claim_press_turn(now)
    }

    /// Counts a press attempt, which starts the wait for the next one.
    pub(crate) fn count_press(&mut self, now: Instant) {
        self.panel.count_press(now);
    }

    pub(crate) fn captions_tab_pressed(&mut self, seen_at: Timestamp) {
        self.buffer
            .append(HuddleLine::CaptionsTabPressed { seen_at });
    }

    /// Works out the health from one walk of the window.
    pub(crate) fn saw_window(
        &mut self,
        sight: WindowSight,
        moment: Moment,
    ) -> Option<HealthChange> {
        let Some(profile) = &self.profile else {
            return self.saw_unreadable_window(moment);
        };
        let verdict = self.judge.window_verdict(
            sight,
            &self.panel,
            self.book.has_tiles(),
            profile,
            &self.slack_version,
            moment.instant,
        );
        self.set_health(verdict, moment)
    }

    /// Works out the health when no layout profile matches the window, so nothing could be read.
    /// The huddle is broken once the captions grace has passed.
    pub(crate) fn saw_unreadable_window(&mut self, moment: Moment) -> Option<HealthChange> {
        let verdict = self
            .judge
            .no_profile_verdict(&self.slack_version, moment.instant);
        self.set_health(verdict, moment)
    }

    /// Works out the health while the user has closed the huddle window and the huddle goes on.
    pub(crate) fn saw_window_closed(&mut self, moment: Moment) -> Option<HealthChange> {
        let verdict = health::closed_window_verdict(&self.panel, moment.instant);
        self.set_health(verdict, moment)
    }

    /// Reads the caption list's rows, given their ids in list order. Calls `read_row` with a
    /// row's index only for rows that may have changed, since each read costs the OS reader.
    pub(crate) fn saw_rows(
        &mut self,
        row_ids: &[Option<String>],
        read_row: impl FnMut(usize) -> RowSight,
        seen_at: Timestamp,
    ) {
        let found = self.unread_list.take();
        self.book
            .saw_rows(&mut self.buffer, row_ids, found, read_row, seen_at);
    }

    /// Takes the overlay's lines, oldest first. No lines means the overlay is gone or empty.
    pub(crate) fn saw_overlay(&mut self, lines: &[Caption], seen_at: Timestamp) {
        self.book.saw_overlay(&mut self.buffer, lines, seen_at);
    }

    /// Logs the overlay's newest line, which no newer line will finish: the caption list is read
    /// instead.
    pub(crate) fn flush_overlay(&mut self) {
        self.book.flush_overlay(&mut self.buffer);
    }

    /// Adds the last overlay line and the `ended` line, and returns every line not yet taken.
    pub(crate) fn end(mut self, seen_at: Timestamp, cause: HuddleEndCause) -> Vec<HuddleLine> {
        self.book.flush_overlay(&mut self.buffer);
        self.buffer.append(HuddleLine::Ended { seen_at, cause });
        self.book.trace_ended();
        self.buffer.take()
    }

    /// Logs a health change and returns it for the watcher to report.
    fn set_health(
        &mut self,
        verdict: Option<HealthChange>,
        moment: Moment,
    ) -> Option<HealthChange> {
        let change = self.judge.settle(verdict, moment.instant)?;
        tracing::info!(
            slack.version = self.slack_version,
            slack.layout_profile = profile_id(self.profile.as_deref()),
            huddle.health = change.state.as_str(),
            "Slack huddle health changed"
        );
        self.buffer.append(HuddleLine::Health {
            seen_at: moment.seen_at,
            state: change.state,
            reason: change.reason.clone(),
        });
        Some(change)
    }
}

fn profile_id(profile: Option<&LayoutProfile>) -> &str {
    profile.map_or("none", |profile| &profile.id)
}
