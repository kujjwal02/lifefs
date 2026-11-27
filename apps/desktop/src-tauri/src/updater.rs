//! The signed updater, lifted from mc (`updates.rs`, 0.14.0) and mrec (`updater.rs`, 0.2.19).
//! It checks hourly and downloads in the background. Settings, General can start a check too
//! (mc `tray.rs:803-812` at 9ea7e3a), and so can the menu bar's "Check for updates", which
//! notifies how the check went (mc `updates.rs:118-140`). The update installs when the user picks it in the tray menu
//! or quits, and never while a call is live: the server's call list decides, and an unreachable
//! server counts as a live call.

use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use serde::Serialize;
use tauri::{AppHandle, Manager as _};
use tauri_plugin_updater::{Update, UpdaterExt as _};

use crate::DesktopState;
use crate::notifications::{self, NoteAlert};
use crate::tray;
use crate::tray::model::UpdateOffer;

const CHECK_INTERVAL: Duration = Duration::from_hours(1);
const CHECK_TIMEOUT: Duration = Duration::from_mins(1);
const DOWNLOAD_TIMEOUT: Duration = Duration::from_mins(10);

/// The updater's lifecycle. The downloaded package lives in `Downloaded`, so no install can run
/// without one.
pub enum UpdatePhase {
    Idle,
    Checking,
    Downloaded {
        update: Box<Update>,
        package: Vec<u8>,
    },
    Installing,
}

pub enum UpdateEvent {
    CheckStarted,
    NoUpdate,
    CheckFailed,
    Downloaded {
        update: Box<Update>,
        package: Vec<u8>,
    },
    InstallStarted,
    InstallFailed,
}

impl UpdatePhase {
    /// `Err` with the unchanged phase when the event does not apply: a second check while one
    /// runs, or an install with nothing downloaded.
    pub fn step(self, event: UpdateEvent) -> Result<Self, Self> {
        match (self, event) {
            // A downloaded update waits for install; checking again would drop the package.
            (Self::Idle, UpdateEvent::CheckStarted) => Ok(Self::Checking),
            (Self::Checking, UpdateEvent::NoUpdate | UpdateEvent::CheckFailed)
            | (Self::Installing, UpdateEvent::InstallFailed) => Ok(Self::Idle),
            (Self::Checking, UpdateEvent::Downloaded { update, package }) => {
                Ok(Self::Downloaded { update, package })
            }
            (Self::Downloaded { .. }, UpdateEvent::InstallStarted) => Ok(Self::Installing),
            (
                phase @ (Self::Idle | Self::Checking | Self::Downloaded { .. } | Self::Installing),
                UpdateEvent::CheckStarted
                | UpdateEvent::NoUpdate
                | UpdateEvent::CheckFailed
                | UpdateEvent::Downloaded { .. }
                | UpdateEvent::InstallStarted
                | UpdateEvent::InstallFailed,
            ) => Err(phase),
        }
    }

    fn ready_version(&self) -> Option<&str> {
        match self {
            Self::Downloaded { update, .. } => Some(update.version.as_str()),
            Self::Idle | Self::Checking | Self::Installing => None,
        }
    }

    fn offer(&self) -> UpdateOffer {
        match self {
            Self::Idle => UpdateOffer::CheckOffered,
            Self::Checking => UpdateOffer::Checking,
            Self::Downloaded { update, .. } => UpdateOffer::Ready {
                version: update.version.clone(),
            },
            Self::Installing => UpdateOffer::Installing,
        }
    }
}

pub struct Updates(Mutex<UpdatePhase>);

impl Default for Updates {
    fn default() -> Self {
        Self(Mutex::new(UpdatePhase::Idle))
    }
}

impl Updates {
    /// Applies `event`. Returns false and keeps the phase when the event does not apply.
    fn apply(&self, event: UpdateEvent) -> bool {
        let mut phase = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let current = std::mem::replace(&mut *phase, UpdatePhase::Idle);
        let (next, is_applied) = match current.step(event) {
            Ok(next) => (next, true),
            Err(kept) => (kept, false),
        };
        *phase = next;
        is_applied
    }

    /// Moves to `Installing` and hands over the package, when one is downloaded.
    fn take_download(&self) -> Option<(Box<Update>, Vec<u8>)> {
        let mut phase = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let current = std::mem::replace(&mut *phase, UpdatePhase::Idle);
        let (download, next) = match current {
            UpdatePhase::Downloaded { update, package } => {
                let kept = UpdatePhase::Downloaded {
                    update: Box::clone(&update),
                    package: Vec::new(),
                };
                (
                    Some((update, package)),
                    kept.step(UpdateEvent::InstallStarted),
                )
            }
            other @ (UpdatePhase::Idle | UpdatePhase::Checking | UpdatePhase::Installing) => {
                (None, Err(other))
            }
        };
        *phase = next.unwrap_or_else(|kept| kept);
        download
    }

    fn ready_version(&self) -> Option<String> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .ready_version()
            .map(str::to_owned)
    }

    fn offer(&self) -> UpdateOffer {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .offer()
    }
}

fn is_off(app: &AppHandle) -> bool {
    cfg!(debug_assertions) || !is_configured(app)
}

/// Shows the phase in the menu bar's update row.
fn show_in_tray(app: &AppHandle) {
    let offer = if is_off(app) {
        UpdateOffer::Off
    } else {
        app.state::<Updates>().offer()
    };
    tray::show_update(app, offer);
}

/// Whether the updater has a public key and an endpoint. A build without them never checks.
#[must_use]
pub fn is_configured(app: &AppHandle) -> bool {
    app.config().plugins.0.get("updater").is_some_and(|config| {
        config
            .get("pubkey")
            .and_then(serde_json::Value::as_str)
            .is_some_and(|key| !key.trim().is_empty())
            && config
                .get("endpoints")
                .and_then(serde_json::Value::as_array)
                .is_some_and(|endpoints| !endpoints.is_empty())
    })
}

/// Starts the hourly check. Dev builds run from `target/`, with no bundle to replace.
pub fn start(app: &AppHandle) {
    if is_off(app) {
        tracing::info!("update checks are off in this build");
        return;
    }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        loop {
            check(&app).await;
            tokio::time::sleep(CHECK_INTERVAL).await;
        }
    });
}

/// What one check found.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum UpdateCheck {
    /// A dev build, or a build with no update address. It never checks.
    Off,
    /// Another check or an install runs now.
    Busy,
    UpToDate,
    /// This version is downloaded. It installs from the menu bar or at quit.
    Ready {
        version: String,
    },
    Failed,
}

/// Checks once and downloads a newer version. The hourly loop, Settings and the menu bar share
/// it, so only one check runs at a time.
pub async fn check(app: &AppHandle) -> UpdateCheck {
    if is_off(app) {
        return UpdateCheck::Off;
    }
    let updates = app.state::<Updates>();
    if let Some(version) = updates.ready_version() {
        return UpdateCheck::Ready { version };
    }
    if !updates.apply(UpdateEvent::CheckStarted) {
        return UpdateCheck::Busy;
    }
    show_in_tray(app);
    let found = checked(app).await;
    let is_failed = match &found {
        UpdateEvent::CheckFailed => true,
        UpdateEvent::CheckStarted
        | UpdateEvent::NoUpdate
        | UpdateEvent::Downloaded { .. }
        | UpdateEvent::InstallStarted
        | UpdateEvent::InstallFailed => false,
    };
    updates.apply(found);
    let ready_version = updates.ready_version();
    show_in_tray(app);
    match ready_version {
        Some(version) => UpdateCheck::Ready { version },
        None if is_failed => UpdateCheck::Failed,
        None => UpdateCheck::UpToDate,
    }
}

/// Checks now, for "Check for updates" in Settings, General. A found update downloads before
/// the reply, so the menu bar offers it at once.
#[tauri::command]
#[specta::specta]
pub async fn check_for_updates(app: AppHandle) -> UpdateCheck {
    check(&app).await
}

/// The menu bar's "Check for updates". Only a check the user asked for says how it went.
pub async fn check_from_menu(app: &AppHandle) {
    let (title, body) = match check(app).await {
        // The menu shows a disabled row in this build, so no click gets here.
        UpdateCheck::Off => return,
        UpdateCheck::Busy => (
            "Checking for updates",
            "A check is already running.".to_owned(),
        ),
        UpdateCheck::UpToDate => (
            "No update",
            format!(
                "lifefs {} is the latest version.",
                app.package_info().version
            ),
        ),
        UpdateCheck::Ready { version } => (
            "Update ready",
            format!("Pick \"Install update {version} and restart\" in the menu bar."),
        ),
        UpdateCheck::Failed => (
            "Could not check for updates",
            "Check the network, then try again.".to_owned(),
        ),
    };
    let alert = NoteAlert {
        title: title.to_owned(),
        body,
        click_target: crate::notifications::UPDATE_ALERT_ID.to_owned(),
    };
    notifications::send(app, alert).await.ok();
}

async fn checked(app: &AppHandle) -> UpdateEvent {
    match download_newer(app).await {
        Ok(Some((update, package))) => {
            tracing::info!(
                update.version = update.version.as_str(),
                "update ready to install"
            );
            UpdateEvent::Downloaded {
                update: Box::new(update),
                package,
            }
        }
        Ok(None) => UpdateEvent::NoUpdate,
        Err(kind) => {
            crate::log::warn(kind, "update check failed");
            UpdateEvent::CheckFailed
        }
    }
}

async fn download_newer(app: &AppHandle) -> Result<Option<(Update, Vec<u8>)>, &'static str> {
    let updater = app.updater().map_err(|_| "update.config")?;
    let checked = tokio::time::timeout(CHECK_TIMEOUT, updater.check())
        .await
        .map_err(|_| "update.check_timeout")?
        .map_err(|_| "update.check_failed")?;
    let Some(update) = checked else {
        return Ok(None);
    };
    let package = tokio::time::timeout(DOWNLOAD_TIMEOUT, update.download(|_, _| {}, || {}))
        .await
        .map_err(|_| "update.download_timeout")?
        .map_err(|_| "update.download_failed")?;
    Ok(Some((update, package)))
}

/// Whether no call is live. Any doubt counts as a live call.
async fn is_call_free(app: &AppHandle) -> bool {
    match app.state::<DesktopState>().server().live_calls().await {
        Ok(calls) => calls.is_empty(),
        Err(error) => {
            tracing::warn!(
                error.kind = error.kind(),
                "could not check for a live call; the update waits"
            );
            false
        }
    }
}

/// The tray's "Install update … and restart".
pub fn install_from_menu(app: &AppHandle) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        if !is_call_free(&app).await {
            let alert = NoteAlert {
                title: "Update waits for the call".to_owned(),
                body: "lifefs installs the update after the live call ends.".to_owned(),
                click_target: crate::notifications::UPDATE_ALERT_ID.to_owned(),
            };
            notifications::send(&app, alert).await.ok();
            return;
        }
        let is_installed = install_now(&app);
        show_in_tray(&app);
        if is_installed {
            app.restart();
        }
    });
}

/// At quit: installs a downloaded update unless a call is live. Blocks for at most the
/// server's request timeout.
pub fn install_at_quit(app: &AppHandle) {
    if app.state::<Updates>().ready_version().is_none() {
        return;
    }
    if tauri::async_runtime::block_on(is_call_free(app)) {
        install_now(app);
    }
}

fn install_now(app: &AppHandle) -> bool {
    let updates = app.state::<Updates>();
    let Some((update, package)) = updates.take_download() else {
        return false;
    };
    if update.install(&package).is_ok() {
        tracing::info!(update.version = update.version.as_str(), "update installed");
        return true;
    }
    tracing::error!(
        error.kind = "update.install_failed",
        "update install failed"
    );
    updates.apply(UpdateEvent::InstallFailed);
    false
}
