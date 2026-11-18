//! App-wide `AppKit` state.

use objc2::MainThreadMarker;
use objc2_app_kit::{NSApplication, NSEvent, NSEventModifierFlags};

/// Brings the app to the front. Off the main thread `AppKit` refuses it, so the call does nothing.
pub fn activate_app() {
    if let Some(main_thread) = MainThreadMarker::new() {
        NSApplication::sharedApplication(main_thread).activate();
    }
}

/// Whether ⌥ is held now, read from the current event state.
#[must_use]
pub fn is_option_held() -> bool {
    NSEvent::modifierFlags_class().contains(NSEventModifierFlags::Option)
}
