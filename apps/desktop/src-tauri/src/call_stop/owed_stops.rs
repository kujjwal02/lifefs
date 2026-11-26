//! The menu Stops the server has not recorded yet. The Mac stopped each call at its press; the
//! server learns of it, with the press time, at the first live read that reaches it, so a Stop
//! pressed while the server is down or slow still ends the server's call at the press. The
//! Stops live in a private file in the app's data folder, so an app restart still delivers them.

use std::collections::BTreeMap;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use jiff::Timestamp;
use lifefs_core::SourceKind;
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager as _};

use super::server_stop::{ServerAnswer, ServerStop};
use super::{Repeat, StopTarget, relay_stop};
use crate::DesktopState;
use crate::live_calls::{LiveCalls, LiveCallsRead};
use crate::server::{ServerClient, ServerError};
use crate::tray::{self, Rebuild};

const FILE_NAME: &str = "owed_stops.json";
/// Where an owed Stops file that does not parse is moved, so a save never overwrites it.
const UNREADABLE_FILE_NAME: &str = "owed_stops.unreadable.json";

/// One menu Stop and its record on the server.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MenuStop {
    pub call_id: String,
    pub source: SourceKind,
    /// The sessions the Mac stopped at the press.
    pub session_ids: Vec<String>,
    /// The call's title, for the menu's row only.
    pub title: Option<String>,
    pub server: ServerStop,
}

/// The owed Stops, by call id. Managed state.
pub struct OwedStops {
    file: PathBuf,
    stops: Mutex<BTreeMap<String, MenuStop>>,
    /// One delivery at a time, so a press and a live read never send the same Stop twice.
    delivering: tokio::sync::Mutex<()>,
}

/// Loads the owed Stops, shows them in the menu and delivers them at each live read that the
/// server answers. Call after the menu is installed and the live reads run.
pub fn start(app: &AppHandle) {
    let file = app
        .state::<DesktopState>()
        .dirs()
        .data_dir()
        .join(FILE_NAME);
    let stops = load(&file);
    for stop in stops.values() {
        show(app, stop);
    }
    app.manage(OwedStops {
        file,
        stops: Mutex::new(stops),
        delivering: tokio::sync::Mutex::new(()),
    });
    tauri::async_runtime::spawn(deliver_on_reads(app.clone()));
}

/// Keeps a Stop pressed at `pressed_at` until the server records it.
pub fn owe(app: &AppHandle, target: &StopTarget, title: Option<String>, pressed_at: Timestamp) {
    let stop = MenuStop {
        call_id: target.call_id.clone(),
        source: target.source,
        session_ids: target.session_ids.clone(),
        title,
        server: ServerStop::pressed(pressed_at),
    };
    show(app, &stop);
    let Some(owed) = app.try_state::<OwedStops>() else {
        crate::log::error(
            "stop.owed_missing",
            "the owed Stops did not load, so an app restart loses this Stop's server record",
        );
        return;
    };
    let mut stops = owed.stops.lock().unwrap_or_else(PoisonError::into_inner);
    stops.insert(stop.call_id.clone(), stop);
    save(&owed.file, &stops);
}

/// Sends each owed Stop to the server once, and relays the Stop to every session the server's
/// reply names that the press did not stop. Returns where each Stop stands after its try, by
/// call id.
pub async fn deliver(app: &AppHandle) -> BTreeMap<String, ServerStop> {
    let mut tried = BTreeMap::new();
    let Some(owed) = app.try_state::<OwedStops>() else {
        return tried;
    };
    let _delivering = owed.delivering.lock().await;
    let pending: Vec<MenuStop> = owed
        .stops
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .values()
        .cloned()
        .collect();
    let server = app.state::<DesktopState>().server();
    for stop in pending {
        let pressed_at = match stop.server {
            ServerStop::Owed { pressed_at, .. } => pressed_at,
            // `keep` drops these, so the list never holds one.
            ServerStop::Recorded | ServerStop::Refused => continue,
        };
        let (answer, ended_sessions) =
            match stop_on_server(&server, &stop.call_id, pressed_at).await {
                Ok(ended_sessions) => (ServerAnswer::Recorded, ended_sessions),
                Err(error) => {
                    crate::log::warn(error.kind(), "the server did not record a menu Stop yet");
                    (ServerAnswer::of(&error), Vec::new())
                }
            };
        let next = stop.server.step(answer);
        log_step(stop.server, answer, next);
        let unrelayed: Vec<String> = ended_sessions
            .into_iter()
            .filter(|session_id| !stop.session_ids.contains(session_id))
            .collect();
        if !unrelayed.is_empty() {
            relay_stop(app, stop.source, Repeat::Write, pressed_at, unrelayed).await;
        }
        let stepped = MenuStop {
            server: next,
            ..stop
        };
        show(app, &stepped);
        tried.insert(stepped.call_id.clone(), next);
        keep(&owed, stepped);
    }
    tried
}

/// Writes `stop` back, or drops it once the server no longer owes it.
fn keep(owed: &OwedStops, stop: MenuStop) {
    let mut stops = owed.stops.lock().unwrap_or_else(PoisonError::into_inner);
    match stop.server {
        ServerStop::Owed { .. } => {
            stops.insert(stop.call_id.clone(), stop);
        }
        ServerStop::Recorded | ServerStop::Refused => {
            stops.remove(&stop.call_id);
        }
    }
    save(&owed.file, &stops);
}

/// Delivers the owed Stops after each live read the server answered: the server is reachable.
async fn deliver_on_reads(app: AppHandle) {
    let mut reads = app.state::<LiveCalls>().subscribe();
    loop {
        let is_answered = matches!(
            &**reads.borrow_and_update(),
            LiveCallsRead::Read { calls: Ok(_), .. }
        );
        let is_owed = app.try_state::<OwedStops>().is_some_and(|owed| {
            !owed
                .stops
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .is_empty()
        });
        if is_answered && is_owed {
            deliver(&app).await;
        }
        if reads.changed().await.is_err() {
            return;
        }
    }
}

/// `POST /calls/{id}/stop` with the press time: ends the call with `user_stopped` at the press,
/// or records the Stop on a call that already ended. Returns every session the Stop ended, which
/// may include a tab that joined after the last read, or one a split moved into the next meeting.
async fn stop_on_server(
    server: &ServerClient,
    call_id: &str,
    pressed_at: Timestamp,
) -> Result<Vec<String>, ServerError> {
    let path = format!("/calls/{call_id}/stop");
    let request = server
        .request(reqwest::Method::POST, &path)?
        .json(&StopBody {
            stopped_at: pressed_at,
        });
    let response = ServerClient::send(request).await?;
    let stopped: crate::server_replies::CallView =
        response.json().await.map_err(ServerError::Reply)?;
    Ok(stopped.session_ids)
}

#[derive(Serialize)]
struct StopBody {
    stopped_at: Timestamp,
}

fn show(app: &AppHandle, stop: &MenuStop) {
    tray::update(app, Rebuild::WhenChanged, |state| {
        state.show_stop(stop.call_id.clone(), stop.title.clone(), stop.server);
    });
}

fn log_step(from: ServerStop, answer: ServerAnswer, to: ServerStop) {
    tracing::info!(
        lifecycle.name = "server_stop",
        lifecycle.event = answer.name(),
        lifecycle.from = from.name(),
        lifecycle.to = to.name(),
        "a menu Stop's server record moved"
    );
}

fn load(file: &Path) -> BTreeMap<String, MenuStop> {
    let text = match std::fs::read_to_string(file) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return BTreeMap::new(),
        Err(_) => {
            crate::log::error(
                "stop.owed_unreadable",
                "the owed Stops file could not be read; their server records wait for it",
            );
            return BTreeMap::new();
        }
    };
    let Ok(stops) = serde_json::from_str::<Vec<MenuStop>>(&text) else {
        crate::log::error(
            "stop.owed_unparsed",
            "the owed Stops file did not parse; it was moved aside and its Stops are not sent",
        );
        let aside = file.with_file_name(UNREADABLE_FILE_NAME);
        if std::fs::rename(file, aside).is_err() {
            crate::log::error(
                "stop.owed_unparsed",
                "the owed Stops file could not be moved",
            );
        }
        return BTreeMap::new();
    };
    stops
        .into_iter()
        .map(|stop| (stop.call_id.clone(), stop))
        .collect()
}

/// Writes `stops` whole through a temporary file, so a crash never leaves half a list. A
/// failed write keeps the Stops in memory: they are still delivered while the app runs.
fn save(file: &Path, stops: &BTreeMap<String, MenuStop>) {
    let listed: Vec<&MenuStop> = stops.values().collect();
    let written = serde_json::to_vec(&listed)
        .map_err(std::io::Error::other)
        .and_then(|bytes| {
            let folder = file.parent().unwrap_or_else(|| Path::new("."));
            let mut staged = tempfile::NamedTempFile::new_in(folder)?;
            staged.write_all(&bytes)?;
            staged.as_file().sync_all()?;
            staged.persist(file).map_err(|failed| failed.error)?;
            Ok(())
        });
    if written.is_err() {
        crate::log::warn(
            "stop.owed_unwritten",
            "the owed Stops file was not written; an app restart loses their server records",
        );
    }
}
