//! Apple's notification center, through the real app bundle. Lifted from mrec
//! (`notifications/mac.rs`, 0.2.19). Unsafe code is allowed in this module only: registering a
//! delegate class and reading Apple's constants have no safe binding. Callback data is bounded
//! and validated; no native object crosses a task.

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
use tauri::Manager as _;
use tokio::sync::{mpsc, oneshot};

use super::{Clicks, NoteAlert, NotifyError, SUBMISSION_TIMEOUT, is_meeting_id};

const IDENTIFIER_PREFIX: &str = "lifefs-";
const MEETING_KEY: &str = "meeting_id";

struct Notifications {
    // The center's delegate property is weak. Own it for the app's lifetime.
    delegate: Option<Retained<NotificationDelegate>>,
    clicks: Mutex<Clicks>,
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
                if let Some(meeting_id) = clicked_meeting(response)
                    && self.ivars().try_send(meeting_id).is_err()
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

pub(super) fn initialize(app: &tauri::AppHandle) {
    let (sender, receiver) = mpsc::channel(16);
    let delegate = autoreleasepool(|_| {
        // The center needs an app bundle. A `cargo tauri dev` binary has none and uses the
        // plugin's notification instead.
        let bundle_id = NSBundle::mainBundle()
            .bundleIdentifier()
            .map(|id| id.to_string());
        if bundle_id.as_deref() != Some(app.config().identifier.as_str()) {
            return None;
        }
        let this = NotificationDelegate::alloc().set_ivars(sender);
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
        Some(delegate)
    });
    if delegate.is_none() {
        tracing::info!("notifications cannot route clicks outside the app bundle");
    }
    app.manage(Notifications {
        delegate,
        clicks: Mutex::new(Some(receiver)),
    });
}

pub(super) fn is_available(app: &tauri::AppHandle) -> bool {
    app.try_state::<Notifications>()
        .is_some_and(|state| state.delegate.is_some())
}

pub(super) fn take_clicks(app: &tauri::AppHandle) -> Clicks {
    app.try_state::<Notifications>()?
        .clicks
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .take()
}

fn content(alert: &NoteAlert) -> Retained<UNMutableNotificationContent> {
    let content = UNMutableNotificationContent::new();
    content.setTitle(&NSString::from_str(&alert.title));
    content.setBody(&NSString::from_str(&alert.body));
    content.setSound(Some(&UNNotificationSound::defaultSound()));
    let info = NSDictionary::from_slices(
        &[&*NSString::from_str(MEETING_KEY)],
        &[&*NSString::from_str(&alert.meeting_id)],
    );
    // SAFETY: Erasing the generic types keeps the immutable NSString keys and values, which are
    // property-list values as setUserInfo requires.
    unsafe { content.setUserInfo(&Retained::cast_unchecked::<NSDictionary>(info)) };
    content
}

fn clicked_meeting(response: &UNNotificationResponse) -> Option<String> {
    let action = response.actionIdentifier();
    // SAFETY: Apple's immutable, process-lifetime constant.
    if action.len() > 128 || &*action != unsafe { UNNotificationDefaultActionIdentifier } {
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
    if info.count() > 16 {
        return None;
    }
    let value = info
        .objectForKey(ns_string!("meeting_id"))?
        .downcast::<NSString>()
        .ok()?
        .to_string();
    is_meeting_id(&value).then_some(value)
}

pub(super) async fn send(alert: NoteAlert) -> Result<(), NotifyError> {
    let (sender, receiver) = oneshot::channel::<Option<isize>>();
    autoreleasepool(|_| {
        let identifier =
            NSString::from_str(&format!("{IDENTIFIER_PREFIX}{}", uuid::Uuid::new_v4()));
        let request = UNNotificationRequest::requestWithIdentifier_content_trigger(
            &identifier,
            &content(&alert),
            None,
        );
        let sender = Mutex::new(Some(sender));
        let completion = RcBlock::new(move |error: *mut NSError| {
            // Native descriptions can hold content or paths; keep only the numeric code.
            // SAFETY: Apple passes nil or a live NSError for the duration of this callback.
            let code = unsafe { error.as_ref() }.map(NSError::code);
            if let Some(sender) = sender.lock().unwrap_or_else(PoisonError::into_inner).take() {
                // The receiver is gone when the wait below timed out; nothing is left to tell.
                sender.send(code).ok();
            }
        });
        UNUserNotificationCenter::currentNotificationCenter()
            .addNotificationRequest_withCompletionHandler(&request, Some(&completion));
    });
    match tokio::time::timeout(SUBMISSION_TIMEOUT, receiver).await {
        Ok(Ok(None)) => Ok(()),
        Ok(Ok(Some(_)) | Err(_)) => Err(NotifyError::Unavailable),
        Err(_) => Err(NotifyError::Timeout),
    }
}
