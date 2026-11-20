//! Finds Slack and its huddle windows, follows the Accessibility permission, and starts and ends
//! huddles.

use std::rc::Rc;
use std::time::{Duration, Instant};

use jiff::Timestamp;

use crate::line::HuddleEndCause;

use super::ax::{self, Element, SlackProcess};
use super::huddle::Huddle;
use super::tree;
use crate::emitter::Emitter;
use crate::lifecycle::{DiscoveryEvent, HuddlePhase};
use crate::line::split_window_title;
use crate::outbox::LineOutbox;
use crate::profile::{self, LayoutProfile};
use crate::tracker::{HealthChange, Moment, WindowTitle};
use crate::{ChannelKeys, HuddleStart, HuddleWindow, Notice, Resume, WatchPaths, WatchSettings};

/// A huddle that waits for its window to show again.
pub(super) enum WaitingHuddle {
    /// The cursor an earlier run stored.
    Stored(Resume),
    /// A huddle this run lost while the outbox still refused some of its lines. The emitter keeps
    /// them, so the huddle continues with its id when its window shows again.
    Held(Emitter),
}

impl WaitingHuddle {
    pub(super) fn reader(&self) -> &crate::ReaderState {
        match self {
            Self::Stored(resume) => &resume.reader,
            Self::Held(emitter) => emitter.state(),
        }
    }

    pub(super) fn admission(&self) -> lifefs_core::CallAdmission {
        match self {
            Self::Stored(resume) => resume.admission,
            Self::Held(emitter) => emitter.admission(),
        }
    }
}

// Walking a window costs one IPC call per attribute per node, so windows are walked less often
// than the cached caption list is read.
const DISCOVERY_INTERVAL: Duration = Duration::from_secs(2);
const PERMISSION_CHECK_INTERVAL: Duration = Duration::from_secs(5);

pub(super) struct Watcher<O, N> {
    pub(super) profiles: Vec<Rc<LayoutProfile>>,
    pub(super) outbox: O,
    pub(super) notify: N,
    pub(super) channel_keys: ChannelKeys,
    is_trusted: Option<bool>,
    permission_checked_at: Option<Instant>,
    discovered_at: Option<Instant>,
    /// A person is in one huddle at a time, so the watcher follows one.
    pub(super) huddle: Option<Huddle>,
    /// A huddle from an earlier run, or one the reader lost, waiting for its window to show
    /// again. It waits until Slack runs and gives a window list without it, never for a fixed
    /// time: after a reboot Slack can take minutes to start. A window shown past the gap limit
    /// is a new huddle.
    pub(super) resume: Option<WaitingHuddle>,
    /// Ended huddles whose last lines the outbox has not taken yet.
    pub(super) draining: Vec<Emitter>,
    /// The outbox refused a line, and the app heard of it. Cleared when the outbox takes a line.
    pub(super) has_reported_refusal: bool,
}

impl<O: LineOutbox, N: FnMut(Notice)> Watcher<O, N> {
    pub(super) fn new(paths: &WatchPaths, resume: Option<Resume>, outbox: O, notify: N) -> Self {
        let (profiles, errors) = profile::load(&paths.layout_override_dir);
        let mut watcher = Self {
            profiles: profiles.into_iter().map(Rc::new).collect(),
            outbox,
            notify,
            channel_keys: paths.channel_keys.clone(),
            is_trusted: None,
            permission_checked_at: None,
            discovered_at: None,
            huddle: None,
            resume: resume.map(WaitingHuddle::Stored),
            draining: Vec::new(),
            has_reported_refusal: false,
        };
        for error in errors {
            tracing::warn!(exception.message = %error, "layout profile skipped");
            (watcher.notify)(Notice::Problem {
                message: error.to_string(),
            });
        }
        watcher
    }

    pub(super) fn tick(&mut self, settings: &WatchSettings) {
        self.drain_ended();
        if !settings.read_captions {
            self.end_huddle(HuddleEndCause::WindowClosed);
            return;
        }
        if !self.check_permission() {
            return;
        }
        if self
            .discovered_at
            .is_none_or(|at| at.elapsed() >= DISCOVERY_INTERVAL)
        {
            self.discovered_at = Some(Instant::now());
            self.discover(settings);
        }
        if let Some(huddle) = &mut self.huddle {
            huddle.read_captions(settings);
            huddle.tracker.beat(Moment::now());
        }
        self.send_lines();
    }

    // The user can grant or revoke the permission at any time, without a relaunch.
    fn check_permission(&mut self) -> bool {
        if self
            .permission_checked_at
            .is_some_and(|at| at.elapsed() < PERMISSION_CHECK_INTERVAL)
        {
            return self.is_trusted == Some(true);
        }
        self.permission_checked_at = Some(Instant::now());
        let is_trusted = ax::is_trusted();
        match (self.is_trusted, is_trusted) {
            (None | Some(true), false) => self.on_permission_missing(),
            (Some(false), true) => self.on_permission_granted(),
            (None | Some(true), true) | (Some(false), false) => {}
        }
        self.is_trusted = Some(is_trusted);
        is_trusted
    }

    fn on_permission_missing(&mut self) {
        tracing::warn!("the Accessibility permission is missing");
        ax::ask_for_trust();
        (self.notify)(Notice::PermissionMissing);
        // Nothing can be read until the grant. The huddle waits for its window after it.
        self.lose_huddle();
    }

    fn on_permission_granted(&mut self) {
        tracing::info!("the Accessibility permission was granted");
        (self.notify)(Notice::PermissionGranted);
    }

    fn discover(&mut self, settings: &WatchSettings) {
        let Some(slack) = ax::find_slack() else {
            // Slack quit, crashed or is updating: the huddle waits for Slack and its window.
            self.lose_huddle();
            return;
        };
        let app = Element::application(slack.pid);
        app.enable_manual_accessibility();
        let windows = match app.windows() {
            Ok(windows) => windows,
            Err(failure) => {
                tracing::debug!(ax.error = failure.0, "Slack window list read failed");
                return;
            }
        };
        let is_seen = windows
            .iter()
            .any(|window| self.discover_window(&slack, &windows, window, settings));
        if !is_seen {
            // Slack runs and listed its windows without the waiting huddle's: it is over.
            self.discard_resume();
            self.handle_missing_window(&windows);
        }
    }

    /// Returns whether this window belongs to the huddle.
    fn discover_window(
        &mut self,
        slack: &SlackProcess,
        windows: &[Element],
        window: &Element,
        settings: &WatchSettings,
    ) -> bool {
        let is_known = self
            .huddle
            .as_ref()
            .is_some_and(|huddle| huddle.window.as_ref() == Some(window));
        let mut place = None;
        if !is_known {
            // A second huddle window is ignored: a person is in one huddle at a time.
            if self
                .huddle
                .as_ref()
                .is_some_and(|huddle| huddle.window.is_some())
            {
                return false;
            }
            place = self.huddle_window_title(window);
            if place.is_none() {
                return false;
            }
        }
        let nodes = match tree::walk(window, &self.profiles) {
            tree::Walk::Read(nodes) => nodes,
            tree::Walk::Busy => {
                // A known window that stays busy is a huddle whose lines are being missed.
                if is_known && let Some(huddle) = &mut self.huddle {
                    let checked = huddle.window_was_busy();
                    self.report_check(checked);
                }
                return is_known;
            }
            // Try again next time.
            tree::Walk::Unbuilt => return is_known,
        };
        let profile = profile::probe_order(&self.profiles, &slack.version)
            .into_iter()
            .find(|profile| {
                nodes
                    .iter()
                    .any(|node| node.has_class(&profile.huddle_window.content_class))
            })
            .cloned();
        if let Some(window_title) = place {
            // A conversation opened in its own window is a child window too. An unreadable child
            // window counts as a huddle only while Slack offers "Leave huddle".
            if profile.is_none() && !tree::is_in_huddle(windows, Some(window), &self.profiles) {
                return false;
            }
            if !self.attach_window(slack, window, window_title, profile.clone(), settings) {
                return false;
            }
        }
        self.note_window_content(slack, window, profile.is_some());
        let Some(huddle) = &mut self.huddle else {
            return false;
        };
        huddle.apply(DiscoveryEvent::WindowSeen);
        huddle.last_seen_at = Timestamp::now();
        if let Some(profile) = profile {
            huddle.tracker.saw_profile(profile, Timestamp::now());
        }
        let checked = huddle.check_window(&nodes, settings);
        self.report_check(checked);
        true
    }

    /// The title parts of `window` when it can be a huddle window.
    fn huddle_window_title(&self, window: &Element) -> Option<WindowTitle> {
        // The sharing toolbar ("Slack") and an untitled window open with a screen share; a
        // huddle window is titled "<channel> - <workspace> - Slack".
        let title = window.title()?;
        let (channel, workspace) = split_window_title(&title)?;
        // The main window can carry the same title shape; a huddle window is a child window.
        tree::is_child_window(window, &self.profiles).then_some(WindowTitle {
            title,
            channel,
            workspace,
        })
    }

    /// Tells the app the huddle's window once its content shows.
    fn note_window_content(&mut self, slack: &SlackProcess, window: &Element, has_profile: bool) {
        let Some(huddle) = &mut self.huddle else {
            return;
        };
        if has_profile && huddle.is_recorded() && !huddle.is_window_hinted {
            huddle.is_window_hinted = true;
            (self.notify)(Notice::HuddleWindowFound {
                huddle_id: huddle.tracker.huddle_id().clone(),
                window: HuddleWindow {
                    pid: slack.pid,
                    title: huddle.window_title.clone(),
                    window_id: window.window_id(),
                },
            });
        }
    }

    /// Gives a window to the huddle whose window was closed while it went on, else starts a new
    /// huddle, or continues the one from the earlier run. Returns whether a huddle has the window.
    fn attach_window(
        &mut self,
        slack: &SlackProcess,
        window: &Element,
        window_title: WindowTitle,
        profile: Option<Rc<LayoutProfile>>,
        settings: &WatchSettings,
    ) -> bool {
        if let Some(huddle) = &mut self.huddle {
            return huddle.reopen_window(window, window_title);
        }
        self.start_huddle(slack, window, window_title, profile, settings);
        true
    }

    fn start_huddle(
        &mut self,
        slack: &SlackProcess,
        window: &Element,
        window_title: WindowTitle,
        profile: Option<Rc<LayoutProfile>>,
        settings: &WatchSettings,
    ) {
        let resumed = self.take_resume(&window_title.channel);
        let start = if resumed.is_some() {
            HuddleStart::Resumed
        } else {
            HuddleStart::New
        };
        let window_title_text = window_title.title.clone();
        let huddle = Huddle::start(
            resumed,
            slack,
            window,
            window_title,
            profile,
            settings,
            &self.channel_keys,
        );
        if huddle.is_recorded() {
            self.announce_start(&huddle, start, slack, window, window_title_text);
        } else {
            self.announce_decline(&huddle, start);
        }
        self.huddle = Some(huddle);
    }

    fn announce_decline(&mut self, huddle: &Huddle, start: HuddleStart) {
        tracing::info!(
            huddle.is_resumed = matches!(start, HuddleStart::Resumed),
            "declined a Slack huddle that started while slack-huddle was paused"
        );
        (self.notify)(Notice::HuddleDeclined {
            reader: huddle.emitter.state().clone(),
        });
    }

    fn announce_start(
        &mut self,
        huddle: &Huddle,
        start: HuddleStart,
        slack: &SlackProcess,
        window: &Element,
        window_title_text: String,
    ) {
        tracing::info!(
            slack.version = slack.version,
            slack.layout_profile = huddle.tracker.layout_profile_id(),
            huddle.is_resumed = matches!(start, HuddleStart::Resumed),
            "Slack huddle started"
        );
        (self.notify)(Notice::HuddleStarted {
            huddle_id: huddle.tracker.huddle_id().clone(),
            channel: huddle.channel.clone(),
            start,
            window: HuddleWindow {
                pid: slack.pid,
                title: window_title_text,
                window_id: huddle
                    .is_window_hinted
                    .then(|| window.window_id())
                    .flatten(),
            },
        });
    }

    // A huddle whose window is gone ends, unless Slack still offers "Leave huddle": the user
    // closed the window and the huddle goes on in the sidebar.
    fn handle_missing_window(&mut self, windows: &[Element]) {
        let Some(huddle) = &mut self.huddle else {
            return;
        };
        let is_still_in_huddle =
            huddle.phase.needs_sidebar_check() && tree::is_in_huddle(windows, None, &self.profiles);
        huddle.apply(DiscoveryEvent::WindowNotFound { is_still_in_huddle });
        match huddle.phase {
            HuddlePhase::Ended => self.end_huddle(HuddleEndCause::WindowClosed),
            HuddlePhase::WindowClosed => {
                let moment = Moment::now();
                huddle.last_seen_at = moment.seen_at;
                if huddle.window.take().is_some() {
                    tracing::info!("Slack huddle window closed; the huddle goes on");
                    huddle.detach(moment.instant);
                }
                let checked = huddle.tracker.saw_window_closed(moment);
                self.report_check(checked);
            }
            HuddlePhase::WindowShown | HuddlePhase::WindowMissed { .. } => {}
        }
    }

    fn report_check(&mut self, checked: Option<HealthChange>) {
        let Some(huddle) = &mut self.huddle else {
            return;
        };
        if !huddle.is_recorded() {
            return;
        }
        if let Some(HealthChange { state, reason }) = checked {
            (self.notify)(Notice::Health {
                huddle_id: huddle.tracker.huddle_id().clone(),
                channel: huddle.channel.clone(),
                state,
                reason,
            });
        }
        // The app tells a recording huddle from a silent one by captions arriving. A row that
        // grows is a caption arriving too, though the line count stays.
        let caption_changes = huddle.tracker.caption_changes();
        if caption_changes > huddle.reported_caption_changes {
            huddle.reported_caption_changes = caption_changes;
            (self.notify)(Notice::CaptionsRead {
                huddle_id: huddle.tracker.huddle_id().clone(),
                caption_lines: huddle.tracker.caption_lines(),
            });
        }
    }
}
