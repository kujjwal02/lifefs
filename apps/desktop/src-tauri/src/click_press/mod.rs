//! Decision 91: a Meet tab's video waits for an invocation of the extension, and the native host
//! wrote a click request into the outbox. The presser posts the extension's `arm-tab-video`
//! shortcut to the browser that started the host, as a real key event by pid, so it never types
//! into another app and works while the browser is behind another app. Chrome runs the command on
//! the active tab of its last focused window. The command only arms a capture that waits for a
//! click, so a press that lands late, or on another tab, never stops or resumes a recording. Only a
//! request younger than 30 s is pressed, at most 3 times and 1 press per 3 s.
//! The extension's notification stays the fallback whenever a press cannot go out.
//!
//! It needs the Accessibility grant, which the user gives in Settings, Recording; the presser
//! never raises the prompt. The key event, the grant check and the pid lookup are unsafe calls,
//! so they live in `lifefs-desktop-macos::key_press`; this module holds the policy.

mod browser_prefs;

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use jiff::{SignedDuration, Timestamp};
use lifefs_outbox::{ClickPresses, ClickRequest, Outbox};

use lifefs_desktop_macos::key_press::{self, PressError, Shortcut, ShortcutError};

/// The manifest's `commands` entry in `apps/extension/manifest.json` that only arms a waiting
/// capture. The user's `record-tab-video` also stops and resumes, so the presser never sends it.
const ARM_TAB_VIDEO_COMMAND: &str = "arm-tab-video";
/// How often the presser reads the click requests. The host writes one as the capture refuses.
const POLL: Duration = Duration::from_secs(1);
/// Presses per request before the presser leaves it to the notification.
const MAX_PRESSES: u32 = 3;
/// At most one press per this long, per request and overall.
const PRESS_INTERVAL: SignedDuration = SignedDuration::from_secs(3);
/// A request older than this is not pressed. Its capture has had time to start, and a request
/// whose settle was lost (a closed port, a restarted worker) must not get presses hours later,
/// when the user grants Accessibility.
const MAX_REQUEST_AGE: SignedDuration = SignedDuration::from_secs(30);

/// Why a press did not go out, as the log tells it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Skip {
    AccessibilityMissing,
    /// The pid is gone, or its app is no Chromium browser this presser knows.
    BrowserNotChromium,
    /// No profile of the browser binds the command: the user cleared it, or another extension
    /// holds the key.
    ShortcutUnbound,
    /// Profiles bind the command to different keys, and the press cannot tell which window
    /// takes it.
    ShortcutAmbiguous,
    ShortcutUnmappable,
    /// The shortcut holds neither Command nor Control, so a press in a window where it is not
    /// bound would type a character.
    ShortcutTypesText,
    PressFailed(PressError),
}

impl Skip {
    const fn as_str(self) -> &'static str {
        match self {
            Self::AccessibilityMissing => "click_press.accessibility_missing",
            Self::BrowserNotChromium => "click_press.browser_not_chromium",
            Self::ShortcutUnbound => "click_press.shortcut_unbound",
            Self::ShortcutAmbiguous => "click_press.shortcut_ambiguous",
            Self::ShortcutUnmappable => "click_press.shortcut_unmappable",
            Self::ShortcutTypesText => "click_press.shortcut_types_text",
            Self::PressFailed(PressError::InvalidPid) => "click_press.invalid_pid",
            Self::PressFailed(PressError::EventNotCreated) => "click_press.event_not_created",
            Self::PressFailed(PressError::KeyNotOnLayout) => "click_press.key_not_on_layout",
        }
    }

    /// Holds for the rest of the request, so the presser stops trying it. The user can grant
    /// Accessibility while the tab waits.
    const fn is_final(self) -> bool {
        match self {
            Self::AccessibilityMissing => false,
            Self::BrowserNotChromium
            | Self::ShortcutUnbound
            | Self::ShortcutAmbiguous
            | Self::ShortcutUnmappable
            | Self::ShortcutTypesText
            | Self::PressFailed(_) => true,
        }
    }
}

/// Whether the outbox read failed last time, so a lasting failure logs once.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OutboxRead {
    Working,
    Failing,
}

/// The last press of this presser, for the overall rate.
#[derive(Debug, Clone, Copy)]
enum LastPress {
    Never,
    At(Timestamp),
}

/// Starts the presser on its own thread for the app's life. The key layout lookup waits on the
/// main thread, so the presser must not run on it.
pub fn start_click_presser(outbox: Arc<Outbox>, extension_id: &'static str) {
    let spawned = std::thread::Builder::new()
        .name("click-presser".to_owned())
        .spawn(move || run(&outbox, extension_id));
    if let Err(error) = spawned {
        tracing::error!(
            error.kind = "click_press.thread_failed",
            exception.message = %error,
            "the tab video click presser did not start"
        );
    }
}

fn run(outbox: &Outbox, extension_id: &str) {
    let mut presser = Presser {
        extension_id,
        last_press: LastPress::Never,
        skipped: HashMap::new(),
    };
    let mut read = OutboxRead::Working;
    loop {
        let turn_started = Instant::now();
        match outbox.click_requests() {
            Ok(requests) => {
                read = OutboxRead::Working;
                presser.turn(outbox, &requests);
            }
            Err(error) => {
                if read == OutboxRead::Working {
                    tracing::warn!(
                        error.kind = "click_press.outbox_failed",
                        exception.message = %error,
                        "the click presser cannot read the outbox"
                    );
                }
                read = OutboxRead::Failing;
            }
        }
        std::thread::sleep(POLL.saturating_sub(turn_started.elapsed()));
    }
}

struct Presser<'a> {
    extension_id: &'a str,
    last_press: LastPress,
    /// The skip each request met last, logged once per request and kind.
    skipped: HashMap<String, Skip>,
}

impl Presser<'_> {
    /// Presses for the first request that is due, if any.
    fn turn(&mut self, outbox: &Outbox, requests: &[ClickRequest]) {
        self.skipped.retain(|session_id, _| {
            requests
                .iter()
                .any(|request| &request.session_id == session_id)
        });
        let now = Timestamp::now();
        if let LastPress::At(at) = self.last_press
            && now.duration_since(at) < PRESS_INTERVAL
        {
            return;
        }
        for request in requests {
            let skipped = self.skipped.get(&request.session_id).copied();
            if skipped.is_some_and(Skip::is_final) || !is_press_due(request, now) {
                continue;
            }
            match self.press(request) {
                Ok(()) => {
                    self.note_press(outbox, request, now);
                    return;
                }
                Err(skip) => self.note_skip(request, skipped, skip),
            }
        }
    }

    fn note_press(&mut self, outbox: &Outbox, request: &ClickRequest, now: Timestamp) {
        self.last_press = LastPress::At(now);
        self.skipped.remove(&request.session_id);
        tracing::info!(
            process.pid = request.browser_pid,
            "pressed the arm tab video shortcut into the browser"
        );
        count_press(outbox, request, now);
    }

    /// Logs a skip once per request and kind, so a lasting cause does not log each second.
    fn note_skip(&mut self, request: &ClickRequest, last_skip: Option<Skip>, skip: Skip) {
        if last_skip != Some(skip) {
            tracing::info!(
                error.kind = skip.as_str(),
                process.pid = request.browser_pid,
                "the arm tab video shortcut was not pressed"
            );
        }
        self.skipped.insert(request.session_id.clone(), skip);
    }

    fn press(&self, request: &ClickRequest) -> Result<(), Skip> {
        // The grant only, never the prompt: Settings asks.
        if !lifefs_accessibility::is_trusted() {
            return Err(Skip::AccessibilityMissing);
        }
        let config_dir = key_press::bundle_id_of(request.browser_pid)
            .and_then(|bundle_id| {
                browser_prefs::config_dir(
                    &bundle_id,
                    key_press::user_data_dir_of(request.browser_pid),
                )
            })
            .ok_or(Skip::BrowserNotChromium)?;
        let shortcut = bound_shortcut(&config_dir, self.extension_id)?;
        if !shortcut.is_text_free() {
            return Err(Skip::ShortcutTypesText);
        }
        key_press::press(request.browser_pid, shortcut).map_err(Skip::PressFailed)
    }
}

fn count_press(outbox: &Outbox, request: &ClickRequest, now: Timestamp) {
    if let Err(error) = outbox.note_click_press(&request.session_id, now) {
        tracing::warn!(
            error.kind = "click_press.outbox_failed",
            exception.message = %error,
            "a press went out but the outbox did not count it"
        );
    }
}

/// The one key every profile of the browser binds to the arm command.
fn bound_shortcut(config_dir: &Path, extension_id: &str) -> Result<Shortcut, Skip> {
    match browser_prefs::bound_shortcuts(config_dir, extension_id, ARM_TAB_VIDEO_COMMAND).as_slice()
    {
        [] => Err(Skip::ShortcutUnbound),
        [text] => Shortcut::from_chrome(text).map_err(|error| match error {
            ShortcutError::UnknownKey
            | ShortcutError::UnknownModifier
            | ShortcutError::NoModifier => Skip::ShortcutUnmappable,
        }),
        [_, _, ..] => Err(Skip::ShortcutAmbiguous),
    }
}

/// A request younger than `MAX_REQUEST_AGE` is due its first press at once, and each later one
/// `PRESS_INTERVAL` after the last, up to `MAX_PRESSES`.
fn is_press_due(request: &ClickRequest, now: Timestamp) -> bool {
    if now.duration_since(request.requested_at) > MAX_REQUEST_AGE {
        return false;
    }
    match request.presses {
        ClickPresses::None => true,
        ClickPresses::Pressed { count, last_at } => {
            count < MAX_PRESSES && now.duration_since(last_at) >= PRESS_INTERVAL
        }
    }
}
