//! What the app holds between commands: its folders, the per-Mac settings file's contents and
//! the server client. Everything the tray shows comes from the server, not from here.

use std::sync::{Mutex, PoisonError, RwLock};

use lifefs_settings::{Appearance, DesktopSettings, SettingsError};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Theme};
use tauri_specta::Event as _;

use crate::app_dirs::AppDirs;
use crate::server::ServerClient;

pub struct DesktopState {
    dirs: AppDirs,
    settings: Mutex<DesktopSettings>,
    server: RwLock<ServerClient>,
}

/// Tells every window the theme changed, so each sets `data-theme`.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type, tauri_specta::Event)]
pub struct AppearanceChanged {
    pub appearance: Appearance,
}

impl DesktopState {
    #[must_use]
    pub fn new(dirs: AppDirs, settings: DesktopSettings, server: ServerClient) -> Self {
        Self {
            dirs,
            settings: Mutex::new(settings),
            server: RwLock::new(server),
        }
    }

    #[must_use]
    pub fn dirs(&self) -> &AppDirs {
        &self.dirs
    }

    #[must_use]
    pub fn settings(&self) -> DesktopSettings {
        self.settings
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    #[must_use]
    pub fn notifies_note_ready(&self) -> bool {
        self.settings
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .notify_note_ready
    }

    /// Changes the settings and writes the file. The change is kept only when the write works.
    ///
    /// # Errors
    ///
    /// `SettingsError::DesktopFile` when the file cannot be written.
    pub fn change_settings(
        &self,
        change: impl FnOnce(&mut DesktopSettings),
    ) -> Result<DesktopSettings, SettingsError> {
        let mut settings = self.settings.lock().unwrap_or_else(PoisonError::into_inner);
        let mut next = settings.clone();
        change(&mut next);
        next.save(&self.dirs.desktop_settings())?;
        *settings = next.clone();
        Ok(next)
    }

    #[must_use]
    pub fn server(&self) -> ServerClient {
        self.server
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Reads the token again, after the user added it to the token file.
    ///
    /// # Errors
    ///
    /// When `LIFEFS_SERVER_URL` is not a URL.
    pub fn reconnect(&self) -> anyhow::Result<ServerClient> {
        let server = ServerClient::from_environment()?;
        *self.server.write().unwrap_or_else(PoisonError::into_inner) = server.clone();
        Ok(server)
    }
}

/// Sets the native theme on every window and tells each webview. `System` hands the theme back
/// to macOS, which then changes it live.
pub fn apply_appearance(app: &AppHandle, appearance: Appearance) {
    app.set_theme(match appearance {
        Appearance::System => None,
        Appearance::Light => Some(Theme::Light),
        Appearance::Dark => Some(Theme::Dark),
    });
    if (AppearanceChanged { appearance }).emit(app).is_err() {
        tracing::debug!(
            error.kind = "window.event_failed",
            "could not tell the windows the theme"
        );
    }
}
