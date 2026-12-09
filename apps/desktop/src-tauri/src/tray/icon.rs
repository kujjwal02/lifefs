//! The picture in the menu bar: a template image while no call is live, the record dot in the
//! menu bar's text colour while one is, and an amber dot while a live call has a problem or a
//! permission a call needs is refused.

use std::sync::{Arc, Mutex, PoisonError};

use lifefs_permissions::PermissionState;
use tauri::image::Image;
use tauri::tray::TrayIcon;
use tauri::{AppHandle, Wry};

use super::model::{CallNow, Feed, TrayState};

pub const IDLE_ICON: &[u8] = include_bytes!("../../icons/tray-idle.png");
// The live icon is not a template, so macOS keeps the dot red and does not recolour the lines.
// The lines carry the menu bar's text colour in the PNG, one file for each menu bar shade. The
// shade comes from the status item's own appearance, so it follows the wallpaper too.
const LIVE_ON_LIGHT_ICON: &[u8] = include_bytes!("../../icons/tray-live-on-light.png");
const LIVE_ON_DARK_ICON: &[u8] = include_bytes!("../../icons/tray-live-on-dark.png");
// The problem icons are the live ones with an amber dot, so the bar shows a problem at a glance.
const PROBLEM_ON_LIGHT_ICON: &[u8] = include_bytes!("../../icons/tray-problem-on-light.png");
const PROBLEM_ON_DARK_ICON: &[u8] = include_bytes!("../../icons/tray-problem-on-dark.png");

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CallIndicator {
    Idle,
    Live,
    /// A live call has a caption or capture problem in view, or a permission a call needs is
    /// refused.
    Problem,
}

impl CallIndicator {
    /// The menu bar dot for `state`. `None` keeps the dot as it was: a server that goes down
    /// mid-call does not stop Meet capturing into the outbox. A refused permission shows amber
    /// with no call live too, as meeting-capture did, since the next call may not record
    /// (decision 138).
    pub(super) fn of(state: &TrayState) -> Option<Self> {
        if has_refused_permission(state) {
            return Some(Self::Problem);
        }
        match &state.call {
            Feed::Read(CallNow::Live { .. }) if state.has_call_problem() => Some(Self::Problem),
            Feed::Read(CallNow::Live { .. }) => Some(Self::Live),
            Feed::Loading | Feed::Read(CallNow::Idle) => Some(Self::Idle),
            Feed::Failed(_) => None,
        }
    }
}

/// Whether Screen Recording, the microphone or Accessibility reads as refused. Without them a
/// call records no video, no voice or no huddle captions.
fn has_refused_permission(state: &TrayState) -> bool {
    let answers = state.permissions;
    [
        answers.screen_recording,
        answers.microphone,
        answers.accessibility,
    ]
    .contains(&PermissionState::Denied)
}

/// The picture in the menu bar. `Idle` is a template image; the others are not.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MenuBarIcon {
    Idle,
    LiveOnLight,
    LiveOnDark,
    ProblemOnLight,
    ProblemOnDark,
}

/// The shade of the menu bar behind the icon, as the status item last reported it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(
    not(target_os = "macos"),
    expect(dead_code, reason = "only the macOS status item reports a shade")
)]
pub enum MenuBarShade {
    Light,
    Dark,
}

#[cfg_attr(
    not(target_os = "macos"),
    expect(dead_code, reason = "only the macOS shade watch logs the shade")
)]
impl MenuBarShade {
    const fn name(self) -> &'static str {
        match self {
            Self::Light => "light",
            Self::Dark => "dark",
        }
    }
}

impl MenuBarIcon {
    fn pick(call: CallIndicator, shade: MenuBarShade) -> Self {
        match (call, shade) {
            (CallIndicator::Idle, _) => Self::Idle,
            (CallIndicator::Live, MenuBarShade::Light) => Self::LiveOnLight,
            (CallIndicator::Live, MenuBarShade::Dark) => Self::LiveOnDark,
            (CallIndicator::Problem, MenuBarShade::Light) => Self::ProblemOnLight,
            (CallIndicator::Problem, MenuBarShade::Dark) => Self::ProblemOnDark,
        }
    }

    fn png(self) -> &'static [u8] {
        match self {
            Self::Idle => IDLE_ICON,
            Self::LiveOnLight => LIVE_ON_LIGHT_ICON,
            Self::LiveOnDark => LIVE_ON_DARK_ICON,
            Self::ProblemOnLight => PROBLEM_ON_LIGHT_ICON,
            Self::ProblemOnDark => PROBLEM_ON_DARK_ICON,
        }
    }

    fn is_template(self) -> bool {
        self == Self::Idle
    }
}

/// The icon handle and what it was last drawn from.
pub struct MenuBarPicture {
    pub icon: TrayIcon<Wry>,
    call: Mutex<CallIndicator>,
    /// Shared with the shade watch, which writes it from the main thread.
    shade: Arc<Mutex<MenuBarShade>>,
    /// `None` when macOS gave the status item no button: the shade then stays light.
    #[cfg(target_os = "macos")]
    _shade_watch: Option<lifefs_desktop_macos::MenuBarShadeWatch>,
}

impl MenuBarPicture {
    /// Starts following the menu bar shade. The icon draws light until the watch reports a
    /// vibrant appearance, which can be after this returns.
    ///
    /// # Errors
    ///
    /// When the status item cannot be reached on the main thread.
    #[cfg_attr(
        not(target_os = "macos"),
        expect(
            clippy::unnecessary_wraps,
            reason = "only the macOS shade watch can fail; other targets keep the macOS signature"
        )
    )]
    pub fn new(app: &AppHandle, icon: TrayIcon<Wry>) -> tauri::Result<Self> {
        let shade = Arc::new(Mutex::new(MenuBarShade::Light));
        // Only the macOS status item reports a shade, so other targets never read the app.
        #[cfg(not(target_os = "macos"))]
        let _ = app;
        Ok(Self {
            #[cfg(target_os = "macos")]
            _shade_watch: watch_shade(app, &icon, &shade)?,
            icon,
            call: Mutex::new(CallIndicator::Idle),
            shade,
        })
    }

    /// Draws the record dot while a call is live, amber at a problem. Nothing is drawn when the
    /// call did not change.
    pub fn show_call(&self, call: CallIndicator) {
        let previous = std::mem::replace(
            &mut *self.call.lock().unwrap_or_else(PoisonError::into_inner),
            call,
        );
        if previous != call {
            self.redraw();
        }
    }

    /// Draws the icon for the current call and menu bar shade. The image and its template flag
    /// are set in one call, so the bar never shows a live image tinted as a template.
    fn redraw(&self) {
        let call = *self.call.lock().unwrap_or_else(PoisonError::into_inner);
        let shade = *self.shade.lock().unwrap_or_else(PoisonError::into_inner);
        let picked = MenuBarIcon::pick(call, shade);
        let changed = Image::from_bytes(picked.png()).and_then(|image| {
            self.icon
                .set_icon_with_as_template(Some(image), picked.is_template())
        });
        if changed.is_err() {
            crate::log::debug(
                "tray.icon_update_failed",
                "could not change the menu bar icon",
            );
        }
    }
}

/// Follows the shade of the menu bar behind the status item. The status item lives on the main
/// thread, so the watch starts there through Tauri's handle to it.
#[cfg(target_os = "macos")]
fn watch_shade(
    app: &AppHandle,
    icon: &TrayIcon<Wry>,
    shade: &Arc<Mutex<MenuBarShade>>,
) -> tauri::Result<Option<lifefs_desktop_macos::MenuBarShadeWatch>> {
    let app = app.clone();
    let shade = Arc::clone(shade);
    icon.with_inner_tray_icon(move |inner| {
        let status_item = inner.ns_status_item()?;
        lifefs_desktop_macos::MenuBarShadeWatch::start(&status_item, move |reported| {
            let next = match reported {
                lifefs_desktop_macos::MenuBarShade::Light => MenuBarShade::Light,
                lifefs_desktop_macos::MenuBarShade::Dark => MenuBarShade::Dark,
            };
            let previous = std::mem::replace(
                &mut *shade.lock().unwrap_or_else(PoisonError::into_inner),
                next,
            );
            // The watch repeats the shade it already reported, so only a change is logged and
            // drawn.
            if previous != next {
                tracing::info!(
                    lifecycle.name = "menu_bar_shade",
                    lifecycle.from = previous.name(),
                    lifecycle.to = next.name(),
                    "the menu bar changed shade"
                );
                if let Some(menu) = tauri::Manager::try_state::<super::TrayMenu>(&app) {
                    menu.picture.redraw();
                }
            }
        })
    })
}
