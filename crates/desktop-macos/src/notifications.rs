//! Apple's notification center, through the real app bundle. Lifted from mrec
//! (`notifications/mac.rs`, 0.2.19). Callback data is bounded; no native object crosses a task.

use std::sync::{Mutex, PoisonError};

use block2::{DynBlock, RcBlock};
use objc2::rc::{Retained, autoreleasepool};
use objc2::runtime::{Bool, ProtocolObject};
use objc2::{AnyThread as _, DefinedClass as _, define_class, msg_send};
use objc2_foundation::{
    NSBundle, NSDictionary, NSError, NSObject, NSObjectProtocol, NSString, ns_string,
};
use objc2_user_notifications::{
    UNAuthorizationOptions, UNMutableNotificationContent, UNNotification,
    UNNotificationDefaultActionIdentifier, UNNotificationPresentationOptions,
    UNNotificationRequest, UNNotificationResponse, UNNotificationSound, UNUserNotificationCenter,
    UNUserNotificationCenterDelegate,
};
use tokio::sync::{mpsc, oneshot};

const IDENTIFIER_PREFIX: &str = "lifefs-";
const CLICK_TARGET_KEY: &str = "click_target";
// Apple's own ids and lifefs's targets are far shorter; a longer value is not ours.
const MAX_CLICK_TARGET_BYTES: usize = 128;
const MAX_USER_INFO_ENTRIES: usize = 16;

/// One notification. A click sends `click_target` back through the clicks channel.
#[derive(Debug, Clone, Copy)]
pub struct Alert<'a> {
    pub title: &'a str,
    pub body: &'a str,
    pub click_target: &'a str,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SubmitError {
    /// macOS answered with an error code.
    Refused { code: isize },
    /// macOS dropped the completion without calling it.
    NoAnswer,
}

/// The registered delegate. Keep it for the app's lifetime: the center holds it weakly.
pub struct NotificationCenter {
    _delegate: Retained<NotificationDelegate>,
}

define_class!(
    // SAFETY: NSObject has no subclass invariants. The only ivar is a thread-safe bounded sender;
    // the callbacks may run on Apple's queue and never touch AppKit or unwind into Objective-C.
    #[unsafe(super(NSObject))]
    #[ivars = mpsc::Sender<String>]
    struct NotificationDelegate;

    // SAFETY: NSObjectProtocol adds no requirements.
    unsafe impl NSObjectProtocol for NotificationDelegate {}

    // SAFETY: The signatures match the generated protocol. Both callbacks call their completion
    // handler exactly once.
    unsafe impl UNUserNotificationCenterDelegate for NotificationDelegate {
        #[unsafe(method(userNotificationCenter:willPresentNotification:withCompletionHandler:))]
        fn will_present(
            &self,
            _center: &UNUserNotificationCenter,
            _notification: &UNNotification,
            completion: &DynBlock<dyn Fn(UNNotificationPresentationOptions)>,
        ) {
            completion.call((UNNotificationPresentationOptions::Banner
                | UNNotificationPresentationOptions::List
                | UNNotificationPresentationOptions::Sound,));
        }

        #[unsafe(method(userNotificationCenter:didReceiveNotificationResponse:withCompletionHandler:))]
        fn did_receive(
            &self,
            _center: &UNUserNotificationCenter,
            response: &UNNotificationResponse,
            completion: &DynBlock<dyn Fn()>,
        ) {
            // No panic may cross into Objective-C, and the completion must run either way.
            let caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                if let Some(target) = clicked_target(response)
                    && self.ivars().try_send(target).is_err()
                {
                    tracing::warn!(error.kind = "notification.click_dropped", "a notification click was dropped");
                }
            }));
            if caught.is_err() {
                tracing::error!(error.kind = "notification.click_panicked", "a notification click handler panicked");
            }
            completion.call(());
        }
    }
);

impl NotificationCenter {
    /// Registers the click delegate and asks for permission the first time. `None` when the
    /// running binary is not the bundle `bundle_id`: the center needs a real app bundle.
    #[must_use]
    pub fn register(bundle_id: &str, clicks: mpsc::Sender<String>) -> Option<Self> {
        autoreleasepool(|_| {
            let running = NSBundle::mainBundle()
                .bundleIdentifier()
                .map(|id| id.to_string());
            if running.as_deref() != Some(bundle_id) {
                return None;
            }
            let this = NotificationDelegate::alloc().set_ivars(clicks);
            // SAFETY: NSObject's init takes no arguments; the ivars are set above.
            let delegate: Retained<NotificationDelegate> = unsafe { msg_send![super(this), init] };
            let center = UNUserNotificationCenter::currentNotificationCenter();
            center.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
            // The first run shows macOS's prompt; later runs return at once with the stored answer.
            let answered = RcBlock::new(|_granted: Bool, _error: *mut NSError| {});
            center.requestAuthorizationWithOptions_completionHandler(
                UNAuthorizationOptions::Alert | UNAuthorizationOptions::Sound,
                &answered,
            );
            Some(Self {
                _delegate: delegate,
            })
        })
    }

    /// Hands one alert to macOS and waits for its answer. The caller bounds the wait.
    ///
    /// # Errors
    ///
    /// `SubmitError` when macOS refuses the request or never answers.
    pub async fn submit(&self, alert: Alert<'_>) -> Result<(), SubmitError> {
        let (sender, receiver) = oneshot::channel::<Option<isize>>();
        autoreleasepool(|_| {
            let identifier =
                NSString::from_str(&format!("{IDENTIFIER_PREFIX}{}", uuid::Uuid::new_v4()));
            let request = UNNotificationRequest::requestWithIdentifier_content_trigger(
                &identifier,
                &content(alert),
                None,
            );
            let sender = Mutex::new(Some(sender));
            let completion = RcBlock::new(move |error: *mut NSError| {
                // Native descriptions can hold content or paths; keep only the numeric code.
                // SAFETY: Apple passes nil or a live NSError for the duration of this callback.
                let code = unsafe { error.as_ref() }.map(NSError::code);
                if let Some(sender) = sender.lock().unwrap_or_else(PoisonError::into_inner).take() {
                    // The receiver is gone when the caller's wait timed out; nothing is left to tell.
                    sender.send(code).ok();
                }
            });
            UNUserNotificationCenter::currentNotificationCenter()
                .addNotificationRequest_withCompletionHandler(&request, Some(&completion));
        });
        match receiver.await {
            Ok(None) => Ok(()),
            Ok(Some(code)) => Err(SubmitError::Refused { code }),
            Err(_) => Err(SubmitError::NoAnswer),
        }
    }
}

fn content(alert: Alert<'_>) -> Retained<UNMutableNotificationContent> {
    let content = UNMutableNotificationContent::new();
    content.setTitle(&NSString::from_str(alert.title));
    content.setBody(&NSString::from_str(alert.body));
    content.setSound(Some(&UNNotificationSound::defaultSound()));
    let info = NSDictionary::from_slices(
        &[&*NSString::from_str(CLICK_TARGET_KEY)],
        &[&*NSString::from_str(alert.click_target)],
    );
    // SAFETY: Erasing the generic types keeps the immutable NSString keys and values, which are
    // property-list values as setUserInfo requires.
    unsafe { content.setUserInfo(&Retained::cast_unchecked::<NSDictionary>(info)) };
    content
}

fn clicked_target(response: &UNNotificationResponse) -> Option<String> {
    let action = response.actionIdentifier();
    // SAFETY: Apple's immutable, process-lifetime constant.
    if action.len() > MAX_CLICK_TARGET_BYTES
        || &*action != unsafe { UNNotificationDefaultActionIdentifier }
    {
        return None;
    }
    let request = response.notification().request();
    if !request
        .identifier()
        .to_string()
        .starts_with(IDENTIFIER_PREFIX)
    {
        return None;
    }
    let info = request.content().userInfo();
    if info.count() > MAX_USER_INFO_ENTRIES {
        return None;
    }
    let target = info
        .objectForKey(ns_string!("click_target"))?
        .downcast::<NSString>()
        .ok()?
        .to_string();
    (target.len() <= MAX_CLICK_TARGET_BYTES).then_some(target)
}
