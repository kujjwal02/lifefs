//! The menu bar's own shade. Since macOS 11 the menu bar follows the wallpaper as well as the
//! light or dark setting, so the system preference cannot tell it. The status item's button
//! draws in the menu bar's appearance, so its `effectiveAppearance` is the shade, and `AppKit`
//! reports each change of it through key-value observing.

use std::ffi::c_void;
use std::panic::{AssertUnwindSafe, catch_unwind};

use dispatch2::MainThreadBound;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{DefinedClass as _, MainThreadMarker, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::{
    NSAppearanceCustomization as _, NSAppearanceNameAccessibilityHighContrastVibrantDark,
    NSAppearanceNameAccessibilityHighContrastVibrantLight, NSAppearanceNameVibrantDark,
    NSAppearanceNameVibrantLight, NSStatusBarButton, NSStatusItem,
};
use objc2_foundation::{
    NSDictionary, NSKeyValueChangeKey, NSKeyValueObservingOptions, NSObject,
    NSObjectNSKeyValueObserverRegistration as _, NSString,
};

/// The shade of the menu bar behind the status item.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenuBarShade {
    /// Dark text on a light bar.
    Light,
    /// Light text on a dark bar.
    Dark,
}

struct ShadeIvars {
    on_change: Box<dyn Fn(MenuBarShade)>,
}

define_class!(
    // SAFETY: NSObject has no subclass invariants. The class is main-thread only: `AppKit` changes
    // a view's appearance on the main thread, and key-value observing calls back on the thread
    // that made the change.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = ShadeIvars]
    struct ShadeObserver;

    impl ShadeObserver {
        // SAFETY: The signature matches `NSKeyValueObserving`. The observer watches one key path
        // on one object, so it needs no context to tell its observations apart.
        #[unsafe(method(observeValueForKeyPath:ofObject:change:context:))]
        fn observe_value(
            &self,
            _key_path: Option<&NSString>,
            object: Option<&AnyObject>,
            _change: Option<&NSDictionary<NSKeyValueChangeKey, AnyObject>>,
            _context: *mut c_void,
        ) {
            let Some(button) = object.and_then(AnyObject::downcast_ref::<NSStatusBarButton>)
            else {
                return;
            };
            let Some(shade) = shade_of(button) else {
                return;
            };
            // No panic may unwind into Objective-C.
            if catch_unwind(AssertUnwindSafe(|| (self.ivars().on_change)(shade))).is_err() {
                tracing::error!(
                    error.kind = "tray.shade_callback_panicked",
                    "the menu bar shade callback panicked"
                );
            }
        }
    }
);

/// The shade, or `None` while the button draws in a plain window appearance. Until the status
/// item is placed, `AppKit` alternates the button between the window's own `Aqua` or `DarkAqua`
/// and the menu bar's `Vibrant` appearance, and the vibrant one still reads light while the
/// window is dark. Only the vibrant names and their Increase contrast variants
/// are the menu bar's, so only they are a shade.
fn shade_of(button: &NSStatusBarButton) -> Option<MenuBarShade> {
    // SAFETY: The names are AppKit constants, valid for the process's life.
    let (vibrant_light, vibrant_dark, contrast_vibrant_light, contrast_vibrant_dark) = unsafe {
        (
            NSAppearanceNameVibrantLight,
            NSAppearanceNameVibrantDark,
            NSAppearanceNameAccessibilityHighContrastVibrantLight,
            NSAppearanceNameAccessibilityHighContrastVibrantDark,
        )
    };
    let name = button.effectiveAppearance().name();
    // Increase contrast swaps the vibrant names for their high-contrast variants.
    if name.isEqualToString(vibrant_dark) || name.isEqualToString(contrast_vibrant_dark) {
        Some(MenuBarShade::Dark)
    } else if name.isEqualToString(vibrant_light) || name.isEqualToString(contrast_vibrant_light) {
        Some(MenuBarShade::Light)
    } else {
        None
    }
}

const KEY_PATH: &str = "effectiveAppearance";

struct Observation {
    button: Retained<NSStatusBarButton>,
    observer: Retained<ShadeObserver>,
}

impl Drop for Observation {
    fn drop(&mut self) {
        // SAFETY: The observer was registered on this button for this key path in `start`, and
        // `MainThreadBound` drops this on the main thread.
        unsafe {
            self.button
                .removeObserver_forKeyPath(&self.observer, &NSString::from_str(KEY_PATH));
        };
    }
}

/// Calls back with the menu bar's shade, once at start and on every change, until dropped.
pub struct MenuBarShadeWatch {
    _observation: MainThreadBound<Observation>,
}

impl MenuBarShadeWatch {
    /// Watches the shade behind `status_item`. `on_change` runs on the main thread, the first
    /// time before this returns. `None` off the main thread or when the item has no button.
    #[must_use]
    pub fn start(
        status_item: &NSStatusItem,
        on_change: impl Fn(MenuBarShade) + 'static,
    ) -> Option<Self> {
        let main_thread = MainThreadMarker::new()?;
        let button = status_item.button(main_thread)?;
        let observer = ShadeObserver::alloc(main_thread).set_ivars(ShadeIvars {
            on_change: Box::new(on_change),
        });
        // SAFETY: `init` is the designated initialiser of `NSObject`, and the ivars are set.
        let observer: Retained<ShadeObserver> = unsafe { msg_send![super(observer), init] };
        // SAFETY: The observer implements `observeValueForKeyPath:`. `Observation` keeps both
        // objects alive and removes the observer before either is released. The context is null.
        unsafe {
            button.addObserver_forKeyPath_options_context(
                &observer,
                &NSString::from_str(KEY_PATH),
                NSKeyValueObservingOptions::Initial | NSKeyValueObservingOptions::New,
                std::ptr::null_mut(),
            );
        }
        Some(Self {
            _observation: MainThreadBound::new(Observation { button, observer }, main_thread),
        })
    }
}
