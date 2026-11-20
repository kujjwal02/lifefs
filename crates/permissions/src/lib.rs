//! macOS privacy authorization, explicit user requests, and bundled-app login items.
//! Never call request or login mutation APIs during startup/status polling. The app
//! supplies the private marker path and the capture helper's path; the helper runs only on an
//! explicit system-audio request.

mod capture_probe;
mod login_item;
#[cfg(target_os = "macos")]
#[allow(unsafe_code)]
mod mac;
mod marker;
mod native_backend;
pub mod status;

pub use crate::capture_probe::CaptureProbe;
pub use crate::login_item::{LoginItemStatus, login_item_status, set_login_item};
pub use crate::native_backend::{NativeBackend, settings_url};
pub use crate::status::{Permission, PermissionState, PermissionStatus};
use async_trait::async_trait;
use std::{
    path::PathBuf,
    sync::{Arc, OnceLock},
};
use tokio::sync::Mutex;

/// The argument that makes the app print its privacy answers and exit; see [`read_records_with`].
pub const RECORDS_ARGUMENT: &str = "--privacy-records";

/// The reader executable and the file identity (device, inode) it had when this process started.
static READER: OnceLock<(PathBuf, (u64, u64))> = OnceLock::new();

/// For the app only, whose `main` answers [`RECORDS_ARGUMENT`] with [`print_records`] before
/// anything else. macOS keeps a process's first privacy answer for its life, so from now on the
/// answers that tell "never asked" from "refused" come from a short-lived run of `executable`,
/// which macOS attributes to the app. Without this call, this process answers.
pub fn read_records_with(executable: PathBuf) {
    if let Some(identity) = file_identity(&executable) {
        // A second call keeps the first reader: the answers must come from one executable.
        let _first_stays = READER.set((executable, identity));
    }
}

/// The reader only while it is still the file this process started from: an update that replaced
/// it may hold a version without the reader argument, which would start a whole app instead.
#[cfg(target_os = "macos")]
fn reader() -> Option<&'static std::path::Path> {
    let (executable, identity) = READER.get()?;
    (file_identity(executable) == Some(*identity)).then_some(executable.as_path())
}

fn file_identity(path: &std::path::Path) -> Option<(u64, u64)> {
    use std::os::unix::fs::MetadataExt;
    let metadata = std::fs::metadata(path).ok()?;
    metadata.is_file().then(|| (metadata.dev(), metadata.ino()))
}

/// Whether this process was started only to print its privacy answers.
#[must_use]
pub fn is_record_reader() -> bool {
    let mut arguments = std::env::args_os().skip(1);
    arguments
        .next()
        .is_some_and(|argument| argument == RECORDS_ARGUMENT)
        && arguments.next().is_none()
}

/// The reader's whole job: print this process's privacy answers on one line. Never prompts or
/// writes.
#[allow(
    clippy::print_stdout,
    reason = "the reader's answer is its standard output"
)]
pub fn print_records() {
    #[cfg(target_os = "macos")]
    println!("{}", mac::record_line());
}

/// A reader's line: four codes (system audio, screen recording, Accessibility, Input
/// Monitoring), each 0 allowed, 1 refused, 2 never asked, anything else unknown.
#[must_use]
pub fn parse_records(line: &str) -> Option<[PermissionState; 4]> {
    let mut codes = line.split_whitespace().map(str::parse::<i64>);
    let mut states = [PermissionState::Unknown; 4];
    for state in &mut states {
        *state = access_state(codes.next()?.ok()?);
    }
    codes.next().is_none().then_some(states)
}

/// Permission service failures deliberately omit native error descriptions and file paths.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// File could not be safely read or atomically written.
    #[error("The permission request record could not be saved or read safely.")]
    Marker,
    /// Native callback failed or timed out.
    #[error("The permission request did not complete.")]
    Native,
    /// A blocking worker stopped unexpectedly.
    #[error("The permission worker stopped unexpectedly.")]
    Worker,
    /// Opening the fixed Settings URL failed.
    #[error("System Settings could not be opened.")]
    OpenSettings,
    /// Login services only work in the installed signed application.
    #[error("Login items require the signed lifefs app bundle; launch the installed app first.")]
    AppBundleRequired,
    /// OS does not support these APIs.
    #[error("Permission integration requires macOS 14 or later.")]
    Unsupported,
}

/// Audio capture owns the only reliable system-audio status/probe implementation.
#[async_trait]
pub trait SystemAudioProbe: Send + Sync {
    /// Cached state; must never prompt or capture. Unknown before any probe/capture result.
    async fn status(&self) -> Result<PermissionState, Error>;
    /// Explicit user action: briefly try a process tap through the engine-owned audio helper.
    async fn request(&self) -> Result<PermissionState, Error>;
}

/// Boundary for native authorization and settings; useful for deterministic engine tests.
#[async_trait]
pub trait PermissionBackend: Send + Sync {
    /// Never prompts. `Unknown` for `SystemAudio` means it cannot be read here, so the audio
    /// probe's last answer is used instead.
    async fn status(&self, permission: Permission) -> Result<PermissionState, Error>;
    /// Always call the native permission API, even if previously denied.
    async fn request(&self, permission: Permission) -> Result<PermissionState, Error>;
    /// Open only the fixed URL returned by `settings_url`.
    async fn open_settings(&self, permission: Permission) -> Result<(), Error>;
}

/// Engine-owned service. Share one instance (Arc) per marker file to serialize requests.
/// Cancelling a request before it starts has no effect; after invoking an OS dialog it
/// cannot dismiss it. Callback waits are bounded, and no detached async task is created.
pub struct Permissions {
    marker: PathBuf,
    backend: Arc<dyn PermissionBackend>,
    audio: Arc<dyn SystemAudioProbe>,
    requests: Mutex<()>,
}

impl Permissions {
    /// Construct without touching disk or requesting permissions. The engine must pass
    /// an absolute path in its already-created private 0700 state root.
    ///
    /// # Errors
    /// [`Error::Marker`] when `marker` is not an absolute path to a file name without `..`.
    pub fn new(marker: PathBuf, audio: Arc<dyn SystemAudioProbe>) -> Result<Self, Error> {
        Self::with_backend(marker, audio, Arc::new(NativeBackend))
    }

    /// The app's constructor: system audio is requested through `capture_helper probe`, where
    /// `capture_helper` is the path of the `lifefs-capture` binary.
    ///
    /// # Errors
    /// [`Error::Marker`] when `marker` is not an absolute path to a file name without `..`.
    pub fn with_capture_helper(marker: PathBuf, capture_helper: PathBuf) -> Result<Self, Error> {
        Self::new(marker, Arc::new(CaptureProbe::new(capture_helper)))
    }

    /// Inject a native boundary; construction never invokes it.
    ///
    /// # Errors
    /// [`Error::Marker`] when `marker` is not an absolute path to a file name without `..`.
    pub fn with_backend(
        marker: PathBuf,
        audio: Arc<dyn SystemAudioProbe>,
        backend: Arc<dyn PermissionBackend>,
    ) -> Result<Self, Error> {
        if !marker.is_absolute()
            || marker.file_name().is_none()
            || marker
                .components()
                .any(|part| matches!(part, std::path::Component::ParentDir))
        {
            return Err(Error::Marker);
        }
        Ok(Self {
            marker,
            backend,
            audio,
            requests: Mutex::new(()),
        })
    }

    /// Read one permission without any side effects or prompt. System audio comes from macOS's
    /// privacy database when that can be read, otherwise from the audio probe's last answer.
    ///
    /// # Errors
    /// The backend's error for any permission but system audio, and the audio probe's error
    /// when the system-audio record cannot be read.
    pub async fn status(&self, permission: Permission) -> Result<PermissionState, Error> {
        if permission != Permission::SystemAudio {
            return self.backend.status(permission).await;
        }
        match self.backend.status(permission).await {
            Ok(PermissionState::Unknown) | Err(_) => self.audio.status().await,
            recorded => recorded,
        }
    }

    /// Snapshot every permission in protocol order, never requesting access. A permission that
    /// cannot be read here (notifications outside the signed app bundle) is `Unknown`, so one
    /// unreadable row does not hide the other six.
    ///
    /// # Errors
    /// None today: an unreadable permission is reported as `Unknown`.
    pub async fn statuses(&self) -> Result<Vec<PermissionStatus>, Error> {
        let mut result = Vec::with_capacity(Permission::ALL.len());
        for permission in Permission::ALL {
            result.push(PermissionStatus {
                permission,
                state: self
                    .status(permission)
                    .await
                    .unwrap_or(PermissionState::Unknown),
            });
        }
        Ok(result)
    }

    /// Explicit user action only. Native request first; a repeat, still-ungranted ask
    /// then opens its Settings pane. Persist after invoking the API even on failure.
    /// A marker failure prevents opening the pane; it never bypasses the native API.
    ///
    /// # Errors
    /// [`Error::Marker`] when the request record cannot be read or saved, [`Error::Worker`] when
    /// the blocking worker stops, [`Error::OpenSettings`] when the Settings pane does not open,
    /// and otherwise the error of the native request.
    pub async fn request(&self, permission: Permission) -> Result<PermissionState, Error> {
        let _guard = self.requests.lock().await;
        let path = self.marker.clone();
        let previous = tokio::task::spawn_blocking(move || marker::read(&path))
            .await
            .map_err(|_| Error::Worker)??;
        let asked = previous.contains(&permission);
        let result = if permission == Permission::SystemAudio {
            self.request_system_audio().await
        } else {
            self.backend.request(permission).await
        };
        let path = self.marker.clone();
        tokio::task::spawn_blocking(move || marker::record(&path, previous, permission))
            .await
            .map_err(|_| Error::Worker)??;
        if asked && !matches!(result, Ok(PermissionState::Granted)) {
            self.backend.open_settings(permission).await?;
        }
        result
    }
}

impl Permissions {
    /// The tap's run shows the prompt. The privacy record, read by a fresh process, gives the
    /// answer: a tap opens and stays silent before the user answers, so the run cannot tell.
    async fn request_system_audio(&self) -> Result<PermissionState, Error> {
        let helper_answer = self.audio.request().await?;
        match self.backend.status(Permission::SystemAudio).await {
            // The crate logs nothing; the caller sees the helper's answer either way.
            Ok(PermissionState::Unknown) | Err(_) => Ok(helper_answer),
            recorded => recorded,
        }
    }
}

/// `AVCaptureDevice` raw authorization mapping; restricted means denied.
#[must_use]
pub const fn microphone_state(raw: isize) -> PermissionState {
    match raw {
        0 => PermissionState::NotDetermined,
        3 => PermissionState::Granted,
        _ => PermissionState::Denied,
    }
}
/// `EventKit` full access only; write-only and unknown values cannot read.
#[must_use]
pub const fn calendar_state(raw: isize) -> PermissionState {
    microphone_state(raw)
}
/// Notification authorization: authorized, provisional and ephemeral can deliver.
#[must_use]
pub const fn notification_state(raw: isize) -> PermissionState {
    match raw {
        0 => PermissionState::NotDetermined,
        2..=4 => PermissionState::Granted,
        _ => PermissionState::Denied,
    }
}
/// Codes shared by `IOHIDCheckAccess` and the privacy database's preflight: 0 allowed,
/// 1 refused, 2 never asked. Anything else is unknown.
#[must_use]
pub const fn access_state(code: i64) -> PermissionState {
    match code {
        0 => PermissionState::Granted,
        1 => PermissionState::Denied,
        2 => PermissionState::NotDetermined,
        _ => PermissionState::Unknown,
    }
}
/// The privacy record, read live, decides. Only when it cannot be read does a public yes/no check
/// answer, and that check can keep its first answer for the process's life: a yes is Granted, and a no
/// stays Unknown, because it cannot tell "never asked" from "refused" (opening Settings for an app
/// macOS never asked shows a list without it). The check runs only then, since some public checks
/// write a refusal for an app macOS never asked.
#[must_use]
pub fn recorded_or(recorded: PermissionState, public: impl FnOnce() -> bool) -> PermissionState {
    if recorded == PermissionState::Unknown && public() {
        PermissionState::Granted
    } else {
        recorded
    }
}

#[cfg(test)]
mod tests;
