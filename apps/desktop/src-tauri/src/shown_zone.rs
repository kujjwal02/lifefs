//! The zone the Mac shows times in (decision 127). Each server poll reads the server's
//! `time_zone_in_effect`. A new zone is written to the settings file, where the native host reads
//! it for the Meet popup, and goes to the menu and to every window. A server that does not answer
//! leaves the cached zone, so times keep their zone while it is down.

use lifefs_settings::{CachedZone, ServerZone};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager as _};
use tauri_specta::Event as _;

use crate::DesktopState;
use crate::server::ServerClient;
use crate::tray::{self, Rebuild};

/// An IANA zone name this app's zone database knows. The webview checks it again against its
/// own Intl, which can lack a zone the app knows.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(transparent)]
pub struct ZoneName(String);

impl ZoneName {
    #[must_use]
    pub fn of(zone: &ServerZone) -> Self {
        Self(zone.name().to_owned())
    }
}

/// Tells every window the zone changed, so each formats times in it.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type, tauri_specta::Event)]
pub struct TimeZoneChanged {
    pub time_zone: ZoneName,
}

/// Which zone name the poll last refused, so a name this Mac lacks is logged once, not at each
/// 10 s poll.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ZoneRead {
    Followed,
    Refused { name: String },
}

/// Shows the cached zone in the menu, and says once when this Mac refuses the cached name. Call
/// once the menu is installed. The poll loop starts from the returned read.
pub fn show_cached(app: &AppHandle) -> ZoneRead {
    let cached = app.state::<DesktopState>().settings().time_zone;
    let shown = cached.shown();
    tray::update(app, Rebuild::WhenChanged, |state| state.time_zone = shown);
    match cached {
        CachedZone::Known(_) => ZoneRead::Followed,
        CachedZone::Refused { name } => {
            warn_refused("time_zone in settings.json", &name, "times show in UTC");
            ZoneRead::Refused { name }
        }
    }
}

/// Reads the server's zone and, when it differs from the cached one, caches and shows it.
pub async fn refresh(app: &AppHandle, server: &ServerClient, last: ZoneRead) -> ZoneRead {
    let name = match server.owner_settings().await {
        Ok(settings) => settings.time_zone_in_effect,
        Err(error) => {
            crate::log::debug(error.kind(), "the server's time zone did not load");
            return last;
        }
    };
    // The one entry check: the menu, the windows and the host then take the zone as valid.
    let Ok(zone) = ServerZone::parse("time_zone_in_effect", &name) else {
        if last != (ZoneRead::Refused { name: name.clone() }) {
            warn_refused(
                "the server's time_zone_in_effect",
                &name,
                "times keep the cached zone",
            );
        }
        return ZoneRead::Refused { name };
    };
    let state = app.state::<DesktopState>();
    if state.settings().time_zone == CachedZone::Known(zone.clone()) {
        return ZoneRead::Followed;
    }
    // A failed write keeps the old zone everywhere, so the menu, the windows and the popup never
    // disagree; the next poll tries again.
    if let Err(error) =
        state.change_settings(|settings| settings.time_zone = CachedZone::Known(zone.clone()))
    {
        crate::log::warn(
            "settings.save_failed",
            &format!("could not cache the server's time zone: {error}"),
        );
        return ZoneRead::Followed;
    }
    let time_zone = ZoneName::of(&zone);
    tray::update(app, Rebuild::WhenChanged, |state| state.time_zone = zone);
    if (TimeZoneChanged { time_zone }).emit(app).is_err() {
        crate::log::debug(
            "window.event_failed",
            "could not tell the windows the time zone",
        );
    }
    ZoneRead::Followed
}

/// The zone name is a setting, not content, so the line names it.
fn warn_refused(field: &str, name: &str, outcome: &str) {
    crate::log::warn(
        "settings.time_zone_unknown",
        &format!("{field}: {name:?} is not a zone this Mac's zone database knows, so {outcome}"),
    );
}
