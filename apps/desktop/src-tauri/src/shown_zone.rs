//! The zone the Mac shows times in (decision 127). Each server poll reads the server's
//! `time_zone_in_effect`. A new zone is written to the settings file, where the native host reads
//! it for the Meet popup, and goes to the menu and to every window. A server that does not answer
//! leaves the cached zone, so times keep their zone while it is down.

use lifefs_settings::ShownZone;
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager as _};
use tauri_specta::Event as _;

use crate::DesktopState;
use crate::server::ServerClient;
use crate::tray::{self, Rebuild};

/// Tells every window the zone changed, so each formats times in it.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type, tauri_specta::Event)]
pub struct TimeZoneChanged {
    /// An IANA zone name, checked against the app's zone database.
    pub time_zone: String,
}

/// Shows the cached zone in the menu. Call once the menu is installed.
pub fn show_cached(app: &AppHandle) {
    let cached = app.state::<DesktopState>().settings().time_zone;
    tray::update(app, Rebuild::WhenChanged, |state| state.time_zone = cached);
}

/// Reads the server's zone and, when it differs from the cached one, caches and shows it.
pub async fn refresh(app: &AppHandle, server: &ServerClient) {
    let name = match server.time_zone_in_effect().await {
        Ok(name) => name,
        Err(error) => {
            crate::log::debug(error.kind(), "the server's time zone did not load");
            return;
        }
    };
    // The one entry check: the menu, the windows and the host then take the zone as valid.
    let Ok(zone) = ShownZone::parse("time_zone_in_effect", &name) else {
        crate::log::warn(
            "settings.time_zone_unknown",
            "the server's time_zone_in_effect is not a zone this app knows, so times keep the cached zone",
        );
        return;
    };
    let state = app.state::<DesktopState>();
    if state.settings().time_zone == zone {
        return;
    }
    // A failed write keeps the old zone everywhere, so the menu, the windows and the popup never
    // disagree; the next poll tries again.
    if let Err(error) = state.change_settings(|settings| settings.time_zone = zone.clone()) {
        crate::log::warn(
            "settings.save_failed",
            &format!("could not cache the server's time zone: {error}"),
        );
        return;
    }
    let time_zone = zone.name().to_owned();
    tray::update(app, Rebuild::WhenChanged, |state| state.time_zone = zone);
    if (TimeZoneChanged { time_zone }).emit(app).is_err() {
        crate::log::debug(
            "window.event_failed",
            "could not tell the windows the time zone",
        );
    }
}
