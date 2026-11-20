//! Whether macOS lets this process record the mic, the system audio and a window. The checks
//! read the state only and run at a segment start and after a failure, never on a timer. They
//! never prompt. The one prompt here is `request_system_audio`, which the app runs on a request.

use std::time::Duration;

use stem_timing::{PermissionService, PermissionState};

/// The permission's state for this process. macOS files a helper's grants under the app that
/// launched it, so this reads the app's grant.
#[must_use]
pub fn permission_state(service: PermissionService) -> PermissionState {
    #[cfg(target_os = "macos")]
    return crate::mac::permission::state(service);
    #[cfg(not(target_os = "macos"))]
    {
        let _ = service;
        PermissionState::Unknown
    }
}

/// Opens the system-audio tap alone for `hold`, so macOS shows its prompt when the app was never
/// asked, then reads the privacy record. The mic stays closed. The prompt outlives the tap, and
/// macOS files the answer when the user gives it, so a caller reads the record again later.
#[must_use]
pub fn request_system_audio(hold: Duration) -> PermissionState {
    #[cfg(target_os = "macos")]
    {
        // The tap's only job is the prompt, so whether it opened is not the answer.
        let tap = crate::mac::tap::RemoteSource::start();
        if let Err(error) = &tap {
            tracing::warn!(exception.message = %error, "the system audio tap did not open");
        }
        std::thread::sleep(hold);
        drop(tap);
        permission_state(PermissionService::AudioCapture)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = hold;
        PermissionState::Unknown
    }
}
