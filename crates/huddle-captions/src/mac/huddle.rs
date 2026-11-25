//! One huddle's window elements, read into observations for its tracker.

use std::collections::BTreeMap;
use std::rc::Rc;
use std::time::Instant;

use jiff::Timestamp;
use lifefs_core::CallAdmission;

use super::ax::{AxFailure, Element, SlackProcess};
use super::tree::{self, Node};
use crate::emitter::Emitter;
use crate::lifecycle::{self, DiscoveryEvent, HuddlePhase};
use crate::profile::LayoutProfile;
use crate::state::{HuddleId, ReaderState};
use crate::tracker::{
    HealthChange, HuddleTracker, ListMatch, Moment, RowSight, Tile, WindowSight, WindowTitle,
};
use crate::{Capture, ChannelKeys, WatchSettings};

pub(super) struct Huddle {
    pub(super) channel: String,
    pub(super) phase: HuddlePhase,
    /// `None` while the user has closed the huddle window and the huddle goes on.
    pub(super) window: Option<Element>,
    /// The current window's whole title, for the app's window hint.
    pub(super) window_title: String,
    /// Whether the app has the current window's id. The app gets the id only once the huddle
    /// content class shows in the window: a conversation popped out of the main window is a
    /// titled child window too, and video must never record it.
    pub(super) window_found: WindowFoundNotice,
    pub(super) tracker: HuddleTracker,
    pub(super) emitter: Emitter,
    pub(super) last_seen_at: Timestamp,
    /// `HuddleTracker::caption_changes` when the app last heard of captions.
    pub(super) reported_caption_changes: u64,
    list: Option<(Element, ListMatch)>,
    /// Reads of the cached list in a row that Slack did not answer in time.
    busy_reads: u32,
    overlay: Option<Element>,
}

/// How far `Notice::HuddleWindowFound` is for the current huddle window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum WindowFoundNotice {
    /// The huddle content has not shown in the window yet.
    Unsent,
    /// The content showed but macOS gave no window id. Each discovery reads it again.
    IdUnread,
    /// The app has the window and its id.
    Sent,
}

impl Huddle {
    /// Starts a huddle, or continues the one `resumed` names. A new huddle is judged here, once,
    /// against the `slack-huddle` pause; a resumed one keeps the judgement of its first run.
    pub(super) fn start(
        resumed: Option<Emitter>,
        slack: &SlackProcess,
        window: &Element,
        window_title: WindowTitle,
        profile: Option<Rc<LayoutProfile>>,
        settings: &WatchSettings,
        channel_keys: &ChannelKeys,
    ) -> Self {
        let moment = Moment::now();
        let channel = window_title.channel.clone();
        let title = window_title.title.clone();
        let is_resumed = resumed.is_some();
        let emitter = resumed.unwrap_or_else(|| {
            let huddle_id = HuddleId::at(moment.seen_at);
            let admission = huddle_id.admission(&settings.pause);
            Emitter::new(
                ReaderState::new(huddle_id, channel_keys.key_of(&channel), moment.seen_at),
                admission,
            )
        });
        let tracker = HuddleTracker::start(
            emitter.huddle_id().clone(),
            is_resumed,
            moment,
            slack.version.clone(),
            profile,
            window_title,
            settings.capture_of(emitter.huddle_id()),
        );
        Self {
            channel,
            phase: HuddlePhase::WindowShown,
            window: Some(window.clone()),
            window_title: title,
            window_found: WindowFoundNotice::Unsent,
            tracker,
            emitter,
            last_seen_at: moment.seen_at,
            reported_caption_changes: 0,
            list: None,
            busy_reads: 0,
            overlay: None,
        }
    }

    /// Whether lifefs records this huddle. A declined one is followed only to see it end.
    pub(super) const fn is_recorded(&self) -> bool {
        match self.emitter.admission() {
            CallAdmission::Record => true,
            CallAdmission::Decline => false,
        }
    }

    /// Moves the lifecycle by one discovery result.
    pub(super) fn apply(&mut self, event: DiscoveryEvent) {
        self.phase = lifecycle::step(self.phase, event);
    }

    /// Forgets the closed window's elements. The rows read so far stay, so the reopened window's
    /// panel adds only new rows.
    pub(super) fn detach(&mut self, now: Instant) {
        self.list = None;
        self.overlay = None;
        self.tracker.list_lost(now);
    }

    /// Reads tiles, finds the caption list and overlay, presses the Captions tab when allowed,
    /// and works out the health. A declined huddle's window is not read.
    pub(super) fn check_window(
        &mut self,
        nodes: &[Node],
        settings: &WatchSettings,
    ) -> Option<HealthChange> {
        if !self.is_recorded() {
            return None;
        }
        let moment = Moment::now();
        let Some(profile) = self.tracker.profile() else {
            return self.tracker.saw_unreadable_window(moment);
        };

        self.tracker
            .saw_tiles(read_tiles(&profile, nodes), moment.seen_at);
        self.refind_list(&profile, nodes);
        self.overlay = nodes
            .iter()
            .find(|node| node.has_class(&profile.overlay.class))
            .map(|node| node.element.clone());
        if self.list.is_none()
            && settings.auto_start_captions
            && settings.capture_of(self.tracker.huddle_id()) == Capture::Recording
        {
            self.press_captions_tab(&profile, nodes, moment);
        }
        self.tracker.saw_window(self.sight(), moment)
    }

    /// Slack did not answer a walk of the huddle's window, so health is judged without one. A
    /// walk makes many reads and times out far more often than a list read, so with a list cached
    /// its own reads say whether Slack answers. With none, the busy walk counts as a busy read.
    pub(super) fn window_was_busy(&mut self) -> Option<HealthChange> {
        if self.list.is_none() {
            self.busy_reads = self.busy_reads.saturating_add(1);
            tracing::debug!(
                huddle.busy_reads = self.busy_reads,
                "Slack did not answer a huddle window walk in time"
            );
        }
        self.tracker.saw_window(self.sight(), Moment::now())
    }

    /// What the window shows the health judge. A busy read is a warning from the first one: a
    /// renderer pause (a GC, a layout pass) lasts under a few seconds, and the judge's settle
    /// time lets it pass, while Slack still busy after it means lines are being missed.
    fn sight(&self) -> WindowSight {
        WindowSight {
            list: self.list.as_ref().map(|(_, level)| *level),
            is_slack_answering: self.busy_reads == 0,
            has_overlay: self.overlay.is_some(),
        }
    }

    /// Finds the caption list in this walk and reads that one from now on. Slack can replace the
    /// list node, and the old node may keep answering with rows that no longer change, so a list
    /// cached for the whole huddle can go silent while it still reads as healthy. A walk without
    /// a list keeps the cached one: the next read of it tells a hidden panel by its error.
    fn refind_list(&mut self, profile: &LayoutProfile, nodes: &[Node]) {
        let Some((found, level)) = tree::find_list(profile, nodes, self.tracker.tile_names())
        else {
            return;
        };
        let matches_cache = self.list.as_ref().map(|(cached, _)| *cached == found);
        tracing::debug!(
            huddle.list_matches_cache = matches_cache.unwrap_or(false),
            "walked the huddle window for the caption list"
        );
        if matches_cache != Some(true) {
            self.busy_reads = 0;
            self.tracker.list_found();
        }
        self.list = Some((found, level));
    }

    fn press_captions_tab(&mut self, profile: &LayoutProfile, nodes: &[Node], moment: Moment) {
        if !self.tracker.claim_press_turn(moment.instant) {
            return;
        }
        let tab = nodes.iter().find(|node| {
            node.dom_id.as_deref() == Some(profile.captions_tab.id.as_str())
                && node.element.title().as_deref() == Some(profile.captions_tab.title.as_str())
        });
        let Some(tab) = tab else {
            return;
        };
        if tab.has_class(&profile.captions_tab.active_class) {
            return;
        }
        self.tracker.count_press(moment.instant);
        self.press(tab, moment);
    }

    fn press(&mut self, tab: &Node, moment: Moment) {
        if let Err(failure) = tab.element.press() {
            warn_press_failed(failure.code());
            return;
        }
        tracing::info!("pressed the Captions tab");
        self.tracker.captions_tab_pressed(moment.seen_at);
    }

    /// Gives the huddle a window again after the user closed it. Returns whether the window is
    /// this huddle's: a window for another channel is not.
    pub(super) fn reopen_window(&mut self, window: &Element, window_title: WindowTitle) -> bool {
        if self.channel != window_title.channel {
            return false;
        }
        tracing::info!("Slack huddle window reopened");
        self.window = Some(window.clone());
        self.window_title = window_title.title;
        // Without huddle content seen, the watcher sends the window once it shows.
        self.window_found = WindowFoundNotice::Unsent;
        true
    }

    /// Reads the cached caption list, or the overlay while the list is missing. While the user
    /// has the huddle stopped, the rows are read so they count as seen, but not logged. A
    /// declined huddle is not read.
    pub(super) fn read_captions(&mut self, settings: &WatchSettings) {
        if !self.is_recorded() {
            return;
        }
        let capture = settings.capture_of(self.tracker.huddle_id());
        self.tracker.set_capture(capture, Timestamp::now());
        let Some(profile) = self.tracker.profile() else {
            return;
        };
        let moment = Moment::now();
        match self.read_list(&profile, moment) {
            ListRead::Kept => {}
            ListRead::Missing => self.read_overlay(&profile, moment),
        }
    }

    /// Reads the rows of the cached caption list. A list that fails for good is dropped.
    fn read_list(&mut self, profile: &LayoutProfile, moment: Moment) -> ListRead {
        let Some((list, level)) = self.list.clone() else {
            return ListRead::Missing;
        };
        match list.children() {
            Ok(rows) => {
                self.busy_reads = 0;
                self.tracker.flush_overlay();
                let row_ids: Vec<Option<String>> = rows.iter().map(Element::dom_id).collect();
                self.tracker.saw_rows(
                    &row_ids,
                    |index| {
                        rows.get(index).map_or(RowSight::Unreadable, |row| {
                            tree::row_sight(profile, row, level)
                        })
                    },
                    moment.seen_at,
                );
                ListRead::Kept
            }
            Err(AxFailure::Busy) => {
                self.list_was_busy();
                ListRead::Kept
            }
            Err(failure @ (AxFailure::Gone | AxFailure::NoValue | AxFailure::Refused(_))) => {
                self.drop_list(failure, moment);
                ListRead::Missing
            }
        }
    }

    fn list_was_busy(&mut self) {
        self.busy_reads = self.busy_reads.saturating_add(1);
        tracing::debug!(
            huddle.busy_reads = self.busy_reads,
            "Slack did not answer a caption list read in time"
        );
    }

    fn drop_list(&mut self, failure: AxFailure, moment: Moment) {
        match failure {
            AxFailure::Gone => {}
            AxFailure::Busy | AxFailure::NoValue | AxFailure::Refused(_) => {
                tracing::debug!(ax.error = failure.code(), "caption list read failed");
            }
        }
        self.list = None;
        self.busy_reads = 0;
        self.tracker.list_lost(moment.instant);
    }

    fn read_overlay(&mut self, profile: &LayoutProfile, moment: Moment) {
        let lines = if let Some(Ok(elements)) = self.overlay.as_ref().map(Element::children) {
            elements
                .iter()
                .filter(|line| line.has_class(&profile.overlay.line_class))
                .filter_map(tree::overlay_line)
                .collect()
        } else {
            self.overlay = None;
            Vec::new()
        };
        self.tracker.saw_overlay(&lines, moment.seen_at);
    }
}

/// What a read of the cached caption list left.
enum ListRead {
    /// The list is still cached: it answered, or Slack was busy.
    Kept,
    /// No list is cached, so the overlay is read.
    Missing,
}

/// The participant tiles by Slack user id.
fn read_tiles(profile: &LayoutProfile, nodes: &[Node]) -> BTreeMap<String, Tile> {
    let mut seen = BTreeMap::new();
    for node in nodes {
        if node.role.as_deref() != Some(profile.tiles.role.as_str()) {
            continue;
        }
        let Some(rest) = node
            .dom_id
            .as_deref()
            .and_then(|id| id.strip_prefix(&profile.tiles.id_prefix))
        else {
            continue;
        };
        // A screen share tile says "View <name>'s screen" and is not a person.
        let Some(name) = node
            .description
            .as_deref()
            .and_then(|description| profile.tile_name(description))
        else {
            continue;
        };
        let (user_id, is_self) = match rest.strip_prefix(&profile.tiles.self_marker) {
            Some(user_id) => (user_id, true),
            None => (rest, false),
        };
        seen.insert(
            user_id.to_owned(),
            Tile {
                name: name.to_owned(),
                is_self,
            },
        );
    }
    seen
}

fn warn_press_failed(ax_error: i32) {
    tracing::warn!(ax.error = ax_error, "could not press the Captions tab");
}
