//! The desktop app's calls into `AppKit`, `UserNotifications`, Quartz key events and `IOKit`
//! power sources. Registering a delegate class, reading Apple's constants, the keyboard layout
//! lookup and the power source list have no safe binding, so the unsafe code lives here and the
//! app crate stays free of it. Every function is safe to call; on other OSes the crate is empty.

#![allow(unsafe_code)]

#[cfg(target_os = "macos")]
mod app_kit;
#[cfg(target_os = "macos")]
mod appearance;
#[cfg(target_os = "macos")]
pub mod key_press;
#[cfg(target_os = "macos")]
mod notifications;
#[cfg(target_os = "macos")]
pub mod power;
#[cfg(target_os = "macos")]
mod status_press;

#[cfg(target_os = "macos")]
pub use app_kit::{activate_app, is_option_held, set_app_icon};
#[cfg(target_os = "macos")]
pub use appearance::{MenuBarShade, MenuBarShadeWatch};
#[cfg(target_os = "macos")]
pub use notifications::{Alert, NotificationCenter, SubmitError};
#[cfg(target_os = "macos")]
pub use status_press::StatusItemPress;
