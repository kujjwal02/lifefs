//! An accessibility press on the status item. tray-icon covers the status item's button with a
//! view of its own that takes every mouse event, and it attaches the menu to the item only while
//! a click shows it. `AXPress` goes to the button itself, which then has no menu and no action,
//! so `VoiceOver`, Switch Control and other accessibility clients could not open the menu. A target
//! and action on the button give them the press a click gets. A mouse click never reaches the
//! button, so it never sends this action.

use std::panic::{AssertUnwindSafe, catch_unwind};

use dispatch2::MainThreadBound;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{DefinedClass as _, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{NSStatusBarButton, NSStatusItem};
use objc2_foundation::NSObject;

struct PressIvars {
    on_press: Box<dyn Fn()>,
}

define_class!(
    // SAFETY: NSObject has no subclass invariants. The class is main-thread only: `AppKit` sends
    // a control's action on the main thread.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = PressIvars]
    struct PressTarget;

    impl PressTarget {
        // SAFETY: The signature matches an `NSControl` action: one sender argument, no result.
        #[unsafe(method(pressed:))]
        fn pressed(&self, _sender: Option<&AnyObject>) {
            // No panic may unwind into Objective-C.
            if catch_unwind(AssertUnwindSafe(|| (self.ivars().on_press)())).is_err() {
                tracing::error!(
                    error.kind = "tray.press_callback_panicked",
                    "the status item press callback panicked"
                );
            }
        }
    }
);

struct Installed {
    button: Retained<NSStatusBarButton>,
    /// The button holds its target weakly, so this keeps it alive.
    _target: Retained<PressTarget>,
}

impl Drop for Installed {
    fn drop(&mut self) {
        // SAFETY: `MainThreadBound` drops this on the main thread. Clearing the target before
        // the target is released leaves the button no dangling pointer.
        unsafe {
            self.button.setTarget(None);
            self.button.setAction(None);
        }
    }
}

/// Calls back when an accessibility client presses the status item, until dropped.
pub struct StatusItemPress {
    _installed: MainThreadBound<Installed>,
}

impl StatusItemPress {
    /// Answers `AXPress` on `status_item` with `on_press`, which runs on the main thread inside
    /// the press. `None` off the main thread or when the item has no button.
    #[must_use]
    pub fn start(status_item: &NSStatusItem, on_press: impl Fn() + 'static) -> Option<Self> {
        let main_thread = MainThreadMarker::new()?;
        let button = status_item.button(main_thread)?;
        let target = PressTarget::alloc(main_thread).set_ivars(PressIvars {
            on_press: Box::new(on_press),
        });
        // SAFETY: `init` is the designated initialiser of `NSObject`, and the ivars are set.
        let target: Retained<PressTarget> = unsafe { msg_send![super(target), init] };
        // SAFETY: `PressTarget` implements `pressed:`. `Installed` keeps the target alive while
        // the button names it, and clears both before it is released.
        unsafe {
            button.setTarget(Some(&target));
            button.setAction(Some(sel!(pressed:)));
        }
        Some(Self {
            _installed: MainThreadBound::new(
                Installed {
                    button,
                    _target: target,
                },
                main_thread,
            ),
        })
    }
}
