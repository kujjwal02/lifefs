//! The backend that asks macOS, and the fixed System Settings pane of each permission.

#[cfg(target_os = "macos")]
use crate::mac;
use crate::{Error, Permission, PermissionBackend, PermissionState};
use async_trait::async_trait;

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
