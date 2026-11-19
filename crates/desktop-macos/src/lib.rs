//! The desktop app's calls into `AppKit` and `UserNotifications`. Registering a delegate class and
//! reading Apple's constants have no safe binding, so the unsafe code lives here and the app
//! crate stays free of it. Every function is safe to call; on other OSes the crate is empty.

#![allow(unsafe_code)]

#[cfg(target_os = "macos")]
mod app_kit;
#[cfg(target_os = "macos")]
mod appearance;
#[cfg(target_os = "macos")]
mod notifications;

#[cfg(target_os = "macos")]
pub use app_kit::{activate_app, is_option_held};
#[cfg(target_os = "macos")]
pub use appearance::{AppearanceWatch, is_system_dark};
#[cfg(target_os = "macos")]
pub use notifications::{Alert, NotificationCenter, SubmitError};
