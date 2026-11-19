//! Whether the signed app starts at login, read and set through `SMAppService`.

use crate::Error;
#[cfg(target_os = "macos")]
use crate::mac;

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
///
/// # Errors
/// [`Error::AppBundleRequired`] outside the signed app, [`Error::Worker`] when the blocking
/// worker stops, and [`Error::Unsupported`] off macOS.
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
///
/// # Errors
/// [`Error::AppBundleRequired`] outside the signed app, [`Error::Native`] when macOS refuses
/// the change, [`Error::Worker`] when the blocking worker stops, and [`Error::Unsupported`]
/// off macOS.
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
