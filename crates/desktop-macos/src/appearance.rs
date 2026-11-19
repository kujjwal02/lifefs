//! The system light or dark setting. The menu bar follows it, whatever appearance the app itself
//! forces for its windows, so the app reads the global preference and not its own appearance.

use std::ptr::NonNull;

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, ProtocolObject};
use objc2_foundation::{
    NSDistributedNotificationCenter, NSNotification, NSNotificationCenter, NSObjectProtocol,
    NSString, NSUserDefaults, ns_string,
};

const THEME_CHANGED: &str = "AppleInterfaceThemeChangedNotification";

/// Whether the system is set to dark. macOS stores `AppleInterfaceStyle` only while dark.
#[must_use]
pub fn is_system_dark() -> bool {
    NSUserDefaults::standardUserDefaults()
        .stringForKey(ns_string!("AppleInterfaceStyle"))
        .is_some_and(|style| style.isEqualToString(ns_string!("Dark")))
}

/// Calls back on every light or dark switch until dropped.
pub struct AppearanceWatch {
    token: Retained<ProtocolObject<dyn NSObjectProtocol>>,
}

// SAFETY: The token is only handed back to the center's thread-safe `removeObserver` on drop.
unsafe impl Send for AppearanceWatch {}
// SAFETY: No method takes `&self`.
unsafe impl Sync for AppearanceWatch {}

impl AppearanceWatch {
    /// `on_change` runs on an Apple queue, possibly before the preference has settled. It must
    /// not call `AppKit`.
    #[must_use]
    pub fn start(on_change: impl Fn() + Send + Sync + 'static) -> Self {
        let block = RcBlock::new(move |_notification: NonNull<NSNotification>| on_change());
        let name = NSString::from_str(THEME_CHANGED);
        let center = NSDistributedNotificationCenter::defaultCenter();
        // SAFETY: The block is `Send + Sync` through its closure bound and ignores its argument.
        // A nil queue runs it on the posting thread. The center retains the block.
        let token = unsafe {
            center.addObserverForName_object_queue_usingBlock(Some(&name), None, None, &block)
        };
        Self { token }
    }
}

impl Drop for AppearanceWatch {
    fn drop(&mut self) {
        let center = NSDistributedNotificationCenter::defaultCenter();
        let center: &NSNotificationCenter = &center;
        let token: &AnyObject = (*self.token).as_ref();
        // SAFETY: The token came from this center's `addObserverForName` call.
        unsafe { center.removeObserver(token) };
    }
}
