use crate::status::{Permission, PermissionState};
use crate::{
    Error, LoginItemStatus, access_state, calendar_state, microphone_state, notification_state,
    parse_records, recorded_or,
};
use block2::RcBlock;
use objc2::{rc::autoreleasepool, runtime::Bool};
use objc2_application_services::{
    AXIsProcessTrusted, AXIsProcessTrustedWithOptions, kAXTrustedCheckOptionPrompt,
};
use objc2_av_foundation::{AVCaptureDevice, AVMediaTypeAudio};
use objc2_core_foundation::{CFBoolean, CFDictionary, CFString, CFType};
use objc2_core_graphics::{
    CGPreflightScreenCaptureAccess, CGRequestListenEventAccess, CGRequestScreenCaptureAccess,
};
use objc2_event_kit::{EKEntityType, EKEventStore};
use objc2_foundation::{NSBundle, NSError};
use objc2_service_management::{SMAppService, SMAppServiceStatus};
use objc2_user_notifications::{
    UNAuthorizationOptions, UNNotificationSettings, UNUserNotificationCenter,
};
use std::{
    ffi::{c_int, c_void},
    io::Read,
    path::Path,
    process::{Command, Stdio},
    ptr::{self, NonNull},
    sync::{Mutex, OnceLock, mpsc},
    time::{Duration, Instant},
};

const CALLBACK_TIMEOUT: Duration = Duration::from_secs(120);

// IOKit's three-way twin of CGPreflightListenEventAccess (IOHIDLib.h). It never prompts.
const LISTEN_EVENT: u32 = 1; // kIOHIDRequestTypeListenEvent
#[link(name = "IOKit", kind = "framework")]
unsafe extern "C" {
    fn IOHIDCheckAccess(request: u32) -> u32;
}

type Preflight = unsafe extern "C" fn(service: *const CFString, options: *const c_void) -> c_int;

/// The privacy database's services, in the order a reader prints them.
const SERVICES: [&str; 4] = [
    "kTCCServiceAudioCapture",
    "kTCCServiceScreenCapture",
    "kTCCServiceAccessibility",
    "kTCCServiceListenEvent",
];

/// The private `TCCAccessPreflight`, opened once with dlopen and never closed.
fn preflight() -> Option<Preflight> {
    static PREFLIGHT: OnceLock<Option<Preflight>> = OnceLock::new();
    *PREFLIGHT.get_or_init(|| {
        // SAFETY: both names are valid C strings, and the handle is kept for the process's life.
        let symbol = unsafe {
            let handle = libc::dlopen(
                c"/System/Library/PrivateFrameworks/TCC.framework/TCC".as_ptr(),
                libc::RTLD_LAZY | libc::RTLD_LOCAL,
            );
            if handle.is_null() {
                return None;
            }
            libc::dlsym(handle, c"TCCAccessPreflight".as_ptr())
        };
        // SAFETY: a non-null result for this symbol is the function
        // `int TCCAccessPreflight(CFStringRef service, CFDictionaryRef options)`.
        (!symbol.is_null())
            .then(|| unsafe { std::mem::transmute::<*mut c_void, Preflight>(symbol) })
    })
}

/// This process's own codes for `SERVICES`: 0 allowed, 1 refused, 2 never asked, -1 unreadable.
/// The public checks are yes/no, so they cannot tell "never asked" from "refused", and system
/// audio has none at all. Never prompts or writes, but macOS keeps the answer for the process's
/// life.
fn own_codes() -> [i64; 4] {
    let Some(preflight) = preflight() else {
        return [-1; 4];
    };
    SERVICES.map(|service| {
        let service = CFString::from_str(service);
        // SAFETY: the signature matches, the string outlives the call, and options may be null.
        i64::from(unsafe { preflight(&raw const *service, ptr::null()) })
    })
}

/// The reader's side: this process's codes on one line.
pub(super) fn record_line() -> String {
    own_codes().map(|code| code.to_string()).join(" ")
}

/// Fresh answers for `SERVICES`. macOS keeps a process's first answer for its life, so a grant
/// made in System Settings would show only after a relaunch, and asking by audit token needs an
/// entitlement lifefs cannot have. So the app starts a short-lived copy of itself to read them; one
/// reading serves the calls within a second of it. Elsewhere this process answers.
fn records() -> [PermissionState; 4] {
    static LAST: Mutex<Option<(Instant, [PermissionState; 4])>> = Mutex::new(None);
    let Some(executable) = crate::reader() else {
        return own_codes().map(access_state);
    };
    let mut last = LAST
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some((at, states)) = *last
        && at.elapsed() < Duration::from_secs(1)
    {
        return states;
    }
    let states = read_child(executable).unwrap_or_else(|| own_codes().map(access_state));
    *last = Some((Instant::now(), states));
    states
}

fn read_child(executable: &Path) -> Option<[PermissionState; 4]> {
    let mut child = Command::new(executable)
        .arg(crate::RECORDS_ARGUMENT)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    // The answer is a few bytes, so it never fills the pipe before the reader exits.
    let deadline = Instant::now() + Duration::from_secs(3);
    let succeeded = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status.success(),
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(5)),
            _ => {
                // The reader is abandoned either way; a failed kill or reap changes nothing here.
                let _already_exited = child.kill();
                let _unreaped = child.wait();
                return None;
            }
        }
    };
    let mut output = String::new();
    child
        .stdout
        .take()?
        .take(256)
        .read_to_string(&mut output)
        .ok()?;
    succeeded.then(|| parse_records(&output)).flatten()
}

pub(super) fn status(permission: Permission) -> Result<PermissionState, Error> {
    autoreleasepool(|_| {
        // SAFETY: only non-prompting authorization/preflight APIs. Native objects stay
        // on this blocking thread inside its pool; the media constant is audio only.
        unsafe {
            Ok(match permission {
                Permission::Microphone => microphone_state(
                    AVCaptureDevice::authorizationStatusForMediaType(
                        AVMediaTypeAudio.ok_or(Error::Native)?,
                    )
                    .0,
                ),
                Permission::SystemAudio => records()[0],
                Permission::ScreenRecording => {
                    recorded_or(records()[1], || CGPreflightScreenCaptureAccess())
                }
                // AXIsProcessTrusted only when the record cannot be read: for an app macOS never
                // asked, that check records a refusal, and macOS derives Input Monitoring from
                // it, so lifefs would be missing from that list.
                Permission::Accessibility => recorded_or(records()[2], || AXIsProcessTrusted()),
                // With no Input Monitoring record of its own, macOS answers from Accessibility's,
                // and so does this read.
                Permission::InputMonitoring => match records()[3] {
                    PermissionState::Unknown => {
                        access_state(i64::from(IOHIDCheckAccess(LISTEN_EVENT)))
                    }
                    state @ (PermissionState::Granted
                    | PermissionState::Denied
                    | PermissionState::NotDetermined) => state,
                },
                Permission::Calendar => {
                    let _store = EKEventStore::new();
                    calendar_state(
                        EKEventStore::authorizationStatusForEntityType(EKEntityType::Event).0,
                    )
                }
                Permission::Notifications => notifications_status()?,
            })
        }
    })
}

pub(super) fn request(permission: Permission) -> Result<PermissionState, Error> {
    autoreleasepool(|_| {
        match permission {
            Permission::Microphone => request_microphone()?,
            Permission::Calendar => request_calendar()?,
            Permission::ScreenRecording => {
                CGRequestScreenCaptureAccess();
            }
            Permission::InputMonitoring => {
                CGRequestListenEventAccess();
            }
            Permission::Accessibility => {
                // SAFETY: explicit user action only; the options dictionary outlives the call.
                unsafe {
                    let options = CFDictionary::<CFType, CFType>::from_slices(
                        &[kAXTrustedCheckOptionPrompt.as_ref()],
                        &[CFBoolean::new(true).as_ref()],
                    );
                    AXIsProcessTrustedWithOptions(Some(options.as_opaque()));
                }
            }
            Permission::Notifications => request_notifications()?,
            Permission::SystemAudio => return Ok(PermissionState::Unknown),
        }
        status(permission)
    })
}

fn request_microphone() -> Result<(), Error> {
    let (sender, receiver) = mpsc::sync_channel(1);
    let block = RcBlock::new(move |granted: Bool| {
        // A send fails only after the wait below timed out, when nobody reads the answer.
        let _timed_out = sender.try_send(granted.as_bool());
    });
    // SAFETY: explicit user action only. The correctly typed completion block is copied by
    // the API; its capture owns only a channel sender and outlives the timeout.
    unsafe {
        AVCaptureDevice::requestAccessForMediaType_completionHandler(
            AVMediaTypeAudio.ok_or(Error::Native)?,
            &block,
        );
    }
    receiver
        .recv_timeout(CALLBACK_TIMEOUT)
        .map_err(|_| Error::Native)?;
    Ok(())
}

fn request_calendar() -> Result<(), Error> {
    let (sender, receiver) = mpsc::sync_channel(1);
    let block = RcBlock::new(move |_: Bool, error: *mut NSError| {
        // A send fails only after the wait below timed out, when nobody reads the answer.
        let _timed_out = sender.try_send(error.is_null());
    });
    // SAFETY: explicit user action only. The correctly typed completion block is copied by
    // the API; its capture owns only a channel sender and outlives the timeout. A fresh
    // event store is used in the caller's pool on a blocking thread.
    unsafe {
        let store = EKEventStore::new();
        store.requestFullAccessToEventsWithCompletion(RcBlock::as_ptr(&block));
    }
    if receiver
        .recv_timeout(CALLBACK_TIMEOUT)
        .map_err(|_| Error::Native)?
    {
        Ok(())
    } else {
        Err(Error::Native)
    }
}

fn request_notifications() -> Result<(), Error> {
    require_bundle()?;
    let (sender, receiver) = mpsc::sync_channel(1);
    let block = RcBlock::new(move |_: Bool, error: *mut NSError| {
        // A send fails only after the wait below timed out, when nobody reads the answer.
        let _timed_out = sender.try_send(error.is_null());
    });
    UNUserNotificationCenter::currentNotificationCenter()
        .requestAuthorizationWithOptions_completionHandler(
            UNAuthorizationOptions::Alert
                | UNAuthorizationOptions::Sound
                | UNAuthorizationOptions::Badge,
            &block,
        );
    if receiver
        .recv_timeout(CALLBACK_TIMEOUT)
        .map_err(|_| Error::Native)?
    {
        Ok(())
    } else {
        Err(Error::Native)
    }
}

fn notifications_status() -> Result<PermissionState, Error> {
    // UNUserNotificationCenter raises an ObjC exception in a non-app process.
    require_bundle()?;
    let (sender, receiver) = mpsc::sync_channel(1);
    let block = RcBlock::new(move |settings: NonNull<UNNotificationSettings>| {
        // SAFETY: callback guarantees a valid settings object for its duration;
        // copy only the scalar state, never transfer the Objective-C object.
        let state = unsafe { notification_state(settings.as_ref().authorizationStatus().0) };
        // A send fails only after the wait below timed out, when nobody reads the answer.
        let _timed_out = sender.try_send(state);
    });
    UNUserNotificationCenter::currentNotificationCenter()
        .getNotificationSettingsWithCompletionHandler(&block);
    receiver
        .recv_timeout(Duration::from_secs(10))
        .map_err(|_| Error::Native)
}

// Security.framework validates the current process's code signature without spawning
// a command or registering any service. CF ownership is balanced on every path.
#[link(name = "Security", kind = "framework")]
unsafe extern "C" {
    fn SecCodeCopySelf(flags: u32, code: *mut *const CFType) -> i32;
    fn SecCodeCheckValidity(code: *const CFType, flags: u32, requirement: *const CFType) -> i32;
}

fn require_bundle() -> Result<(), Error> {
    let bundle = NSBundle::mainBundle();
    let identifier = bundle.bundleIdentifier().map(|value| value.to_string());
    if identifier.as_deref() != Some("app.lifefs.desktop")
        || !std::path::Path::new(&bundle.bundlePath().to_string())
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("app"))
    {
        return Err(Error::AppBundleRequired);
    }
    // SAFETY: out-pointer is initialized by Security; on success it is a retained
    // CF object. Adopt its +1 ownership and drop it even if validation fails.
    unsafe {
        let mut code = ptr::null();
        if SecCodeCopySelf(0, &raw mut code) != 0 {
            return Err(Error::AppBundleRequired);
        }
        let code = objc2_core_foundation::CFRetained::from_raw(
            NonNull::new(code.cast_mut()).ok_or(Error::AppBundleRequired)?,
        );
        if SecCodeCheckValidity(&raw const *code, 0, ptr::null()) != 0 {
            return Err(Error::AppBundleRequired);
        }
    }
    Ok(())
}

fn login_value(status: SMAppServiceStatus) -> LoginItemStatus {
    match status {
        SMAppServiceStatus::Enabled => LoginItemStatus::Enabled,
        SMAppServiceStatus::RequiresApproval => LoginItemStatus::RequiresApproval,
        SMAppServiceStatus::NotRegistered => LoginItemStatus::NotRegistered,
        _ => LoginItemStatus::NotFound,
    }
}

pub(super) fn login_status() -> Result<LoginItemStatus, Error> {
    autoreleasepool(|_| {
        require_bundle()?;
        // SAFETY: signed app bundle verified; status reads do not register anything.
        Ok(unsafe { login_value(SMAppService::mainAppService().status()) })
    })
}

pub(super) fn set_login(enabled: bool) -> Result<LoginItemStatus, Error> {
    autoreleasepool(|_| {
        require_bundle()?;
        // SAFETY: explicit user action in verified app bundle. Main app service is
        // a valid retained object scoped to the blocking thread and pool.
        unsafe {
            let service = SMAppService::mainAppService();
            if enabled {
                service.registerAndReturnError()
            } else {
                service.unregisterAndReturnError()
            }
            .map_err(|_| Error::Native)?;
            Ok(login_value(service.status()))
        }
    })
}
