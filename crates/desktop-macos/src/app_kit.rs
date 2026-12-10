//! App-wide `AppKit` state.

use objc2::{AnyThread, MainThreadMarker};
use objc2_app_kit::{NSApplication, NSEvent, NSEventModifierFlags, NSImage};
use objc2_foundation::NSData;

/// Brings the app to the front. Off the main thread `AppKit` refuses it, so the call does nothing.
pub fn activate_app() {
    if let Some(main_thread) = MainThreadMarker::new() {
        NSApplication::sharedApplication(main_thread).activate();
    }
}

/// Sets the app's Dock and app switcher icon from encoded image bytes, such as a PNG. Returns
/// false when the bytes do not decode or the call is off the main thread.
#[must_use]
pub fn set_app_icon(image_bytes: &[u8]) -> bool {
    let Some(main_thread) = MainThreadMarker::new() else {
        return false;
    };
    let encoded = NSData::with_bytes(image_bytes);
    let Some(image) = NSImage::initWithData(NSImage::alloc(), &encoded) else {
        return false;
    };
    // SAFETY: the image is a valid, retained `NSImage`, and the call runs on the main thread.
    unsafe {
        NSApplication::sharedApplication(main_thread).setApplicationIconImage(Some(&image));
    }
    true
}

/// Whether ⌥ is held now, read from the current event state.
#[must_use]
pub fn is_option_held() -> bool {
    NSEvent::modifierFlags_class().contains(NSEventModifierFlags::Option)
}
