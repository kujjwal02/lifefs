//! What the app holds between commands: its folders, the per-Mac settings file's contents and
//! the server client. Everything the tray shows comes from the server, not from here.

use std::sync::{Mutex, PoisonError, RwLock};
use std::time::{Duration, Instant};

use lifefs_settings::{Appearance, DesktopSettings, SettingsError};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Theme};
use tauri_specta::Event as _;

use crate::app_dirs::AppDirs;
use crate::server::{ServerAddress, ServerClient};

pub struct DesktopState {
    dirs: AppDirs,
    settings: Mutex<DesktopSettings>,
    address: ServerAddress,
    server: RwLock<ServerClient>,
    /// When a window last made the app read the token files again; see `may_reread_tokens`.
    last_token_reread: Mutex<Option<Instant>>,
}

/// The page asks for its connection before each request, so a missing token is read again at
/// most this often rather than on every request.
const TOKEN_REREAD_EVERY: Duration = Duration::from_secs(5);

/// Tells every window the theme changed, so each sets `data-theme`.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type, tauri_specta::Event)]
pub struct AppearanceChanged {
    pub appearance: Appearance,
}

impl DesktopState {
    #[must_use]
    pub fn new(
        dirs: AppDirs,
        settings: DesktopSettings,
        address: ServerAddress,
        server: ServerClient,
    ) -> Self {
        Self {
            dirs,
            settings: Mutex::new(settings),
            address,
            server: RwLock::new(server),
            last_token_reread: Mutex::new(None),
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

    /// Whether a window may make the app read the token files again now, and if so, counts this
    /// as the read.
    pub fn may_reread_tokens(&self) -> bool {
        let mut last = self
            .last_token_reread
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let is_due = last.is_none_or(|at| at.elapsed() >= TOKEN_REREAD_EVERY);
        if is_due {
            *last = Some(Instant::now());
        }
        is_due
    }

    pub const fn address(&self) -> &ServerAddress {
        &self.address
    }

    /// Reads the tokens again, after the user or the app's own server wrote the token files.
    ///
    /// # Errors
    ///
    /// When the HTTP client cannot start.
    pub fn reconnect(&self) -> anyhow::Result<ServerClient> {
        let server = ServerClient::new(&self.address)?;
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
