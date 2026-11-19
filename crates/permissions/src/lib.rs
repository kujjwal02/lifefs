//! macOS privacy authorization, explicit user requests, and bundled-app login items.
//! Never call request or login mutation APIs during startup/status polling. The app
//! supplies the private marker path and the capture helper's path; the helper runs only on an
//! explicit system-audio request.

#[cfg(target_os = "macos")]
#[allow(unsafe_code)]
mod mac;
mod capture_probe;
mod marker;
pub mod status;

pub use crate::capture_probe::{CaptureProbe, summary_state};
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
        let _ = READER.set((executable, identity));
    }
}

/// The reader only while it is still the file this process started from: an update that replaced
/// it may hold a version without the reader argument, which would start a whole app instead.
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
    pub fn new(marker: PathBuf, audio: Arc<dyn SystemAudioProbe>) -> Result<Self, Error> {
        Self::with_backend(marker, audio, Arc::new(NativeBackend))
    }

    /// The app's constructor: system audio is requested through `capture_helper probe`, where
    /// `capture_helper` is the path of the `lifefs-capture` binary.
    pub fn with_capture_helper(marker: PathBuf, capture_helper: PathBuf) -> Result<Self, Error> {
        Self::new(marker, Arc::new(CaptureProbe::new(capture_helper)))
    }

    /// Inject a native boundary; construction never invokes it.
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
    pub async fn request(&self, permission: Permission) -> Result<PermissionState, Error> {
        let _guard = self.requests.lock().await;
        let path = self.marker.clone();
        let previous = tokio::task::spawn_blocking(move || marker::read(&path))
            .await
            .map_err(|_| Error::Worker)??;
        let asked = previous.contains(&permission);
        let result = if permission == Permission::SystemAudio {
            self.audio.request().await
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

/// Native backend. Its status methods are safe to poll; request methods may prompt.
pub struct NativeBackend;

#[async_trait]
impl PermissionBackend for NativeBackend {
    async fn status(&self, permission: Permission) -> Result<PermissionState, Error> {
        #[cfg(target_os = "macos")]
        {
            tokio::task::spawn_blocking(move || mac::status(permission))
                .await
                .map_err(|_| Error::Worker)?
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = permission;
            Err(Error::Unsupported)
        }
    }
    async fn request(&self, permission: Permission) -> Result<PermissionState, Error> {
        #[cfg(target_os = "macos")]
        {
            tokio::task::spawn_blocking(move || mac::request(permission))
                .await
                .map_err(|_| Error::Worker)?
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = permission;
            Err(Error::Unsupported)
        }
    }
    async fn open_settings(&self, permission: Permission) -> Result<(), Error> {
        let mut child = tokio::process::Command::new("/usr/bin/open")
            .arg(settings_url(permission))
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .map_err(|_| Error::OpenSettings)?;
        let result = tokio::time::timeout(std::time::Duration::from_secs(10), child.wait())
            .await
            .map_err(|_| Error::OpenSettings)?
            .map_err(|_| Error::OpenSettings)?;
        if result.success() {
            Ok(())
        } else {
            Err(Error::OpenSettings)
        }
    }
}

/// Fixed allowlisted pane URLs; never interpolate caller input.
#[must_use]
pub const fn settings_url(permission: Permission) -> &'static str {
    match permission {
        Permission::Microphone => {
            "x-apple.systempreferences:com.apple.preference.security?Privacy_Microphone"
        }
        Permission::SystemAudio => {
            "x-apple.systempreferences:com.apple.preference.security?Privacy_AudioCapture"
        }
        Permission::ScreenRecording => {
            "x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture"
        }
        Permission::Accessibility => {
            "x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility"
        }
        Permission::InputMonitoring => {
            "x-apple.systempreferences:com.apple.preference.security?Privacy_ListenEvent"
        }
        Permission::Calendar => {
            "x-apple.systempreferences:com.apple.preference.security?Privacy_Calendars"
        }
        Permission::Notifications => {
            "x-apple.systempreferences:com.apple.Notifications-Settings.extension?id=app.lifefs.desktop"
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

/// `SMAppService` status (local implementation detail, not a new RPC type).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoginItemStatus {
    /// Not registered.
    NotRegistered,
    /// Runs at login.
    Enabled,
    /// The user must approve it in Login Items.
    RequiresApproval,
    /// Service is not present.
    NotFound,
}

/// Read login service status from the signed app bundle; never registers it.
pub async fn login_item_status() -> Result<LoginItemStatus, Error> {
    #[cfg(target_os = "macos")]
    {
        tokio::task::spawn_blocking(mac::login_status)
            .await
            .map_err(|_| Error::Worker)?
    }
    #[cfg(not(target_os = "macos"))]
    {
        Err(Error::Unsupported)
    }
}

/// Explicitly apply `GeneralSettings.launch_at_login`. Only call in the signed app.
pub async fn set_login_item(enabled: bool) -> Result<LoginItemStatus, Error> {
    #[cfg(target_os = "macos")]
    {
        tokio::task::spawn_blocking(move || mac::set_login(enabled))
            .await
            .map_err(|_| Error::Worker)?
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = enabled;
        Err(Error::Unsupported)
    }
}

#[cfg(test)]
mod tests;
