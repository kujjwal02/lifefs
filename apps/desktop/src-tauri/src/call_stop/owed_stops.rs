//! The menu Stops the server has not recorded yet. The Mac stopped each call at its press; the
//! server learns of it, with the press time, at the first live read that reaches it, so a Stop
//! pressed while the server is down or slow still ends the server's call at the press. The
//! Stops live in a private file in the app's data folder, so an app restart still delivers them.
//! A Resume pressed before the server recorded the Stop takes it out unsent ([`ServerStop`]).

use std::collections::BTreeMap;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use jiff::Timestamp;
use lifefs_core::{ClosedSet as _, SourceKind};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager as _};

use super::server_stop::{ServerAnswer, ServerStop, StopEvent, StopRoute};
use super::{Repeat, StopKey, StopPress, relay_stop};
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
    pub key: StopKey,
    pub source: SourceKind,
    /// The sessions the Mac stopped at the press.
    pub session_ids: Vec<String>,
    /// The call's title, for the menu's row only.
    pub title: Option<String>,
    /// The press, on the Mac's clock: the Stop's instant here and on the server.
    pub pressed_at: Timestamp,
    pub server: ServerStop,
}

/// The owed Stops, by what each names. Managed state.
pub struct OwedStops {
    file: PathBuf,
    stops: Mutex<BTreeMap<StopKey, MenuStop>>,
    /// One delivery or Resume at a time, so a press and a live read never send the same Stop
    /// twice, and a Resume never lands while its Stop is on the way.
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
pub fn owe(app: &AppHandle, press: StopPress, pressed_at: Timestamp) {
    let stop = MenuStop {
        key: press.key,
        source: press.source,
        session_ids: press.session_ids,
        title: press.title,
        pressed_at,
        server: ServerStop::PRESSED,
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
    stops.insert(stop.key.clone(), stop);
    save(&owed.file, &stops);
}

/// Steps the Stop `key` names, if the server still owes it, to `Resumed`, so it is never sent.
/// Waits for a delivery under way, so the server records a Stop it is sent before the Resume
/// reaches the source. Returns where the Stop stood before, `None` when it was not owed.
pub async fn resume(app: &AppHandle, key: &StopKey) -> Option<ServerStop> {
    let owed = app.try_state::<OwedStops>()?;
    let _delivering = owed.delivering.lock().await;
    let mut stops = owed.stops.lock().unwrap_or_else(PoisonError::into_inner);
    let stop = stops.remove(key)?;
    log_step(
        stop.server,
        StopEvent::ResumePressed,
        stop.server.step(StopEvent::ResumePressed),
    );
    save(&owed.file, &stops);
    Some(stop.server)
}

/// Sends each owed Stop to the server once, and relays the Stop to every session the server's
/// reply names that the press did not stop. Returns where each Stop stands after its try.
pub async fn deliver(app: &AppHandle) -> BTreeMap<StopKey, ServerStop> {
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
        match stop.server {
            ServerStop::Owed { .. } => {}
            // `keep` and `resume` drop these, so the list never holds one.
            ServerStop::Recorded | ServerStop::Refused | ServerStop::Resumed => continue,
        }
        let pressed_at = stop.pressed_at;
        let (answer, ended_sessions) = match stop_on_server(&server, &stop).await {
            Ok(ended_sessions) => (ServerAnswer::Recorded, ended_sessions),
            Err(error) => {
                crate::log::warn(error.kind(), "the server did not record a menu Stop yet");
                (ServerAnswer::of(&error, route_of(&stop.key)), Vec::new())
            }
        };
        let event = StopEvent::Answered(answer);
        let next = stop.server.step(event);
        log_step(stop.server, event, next);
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
        tried.insert(stepped.key.clone(), next);
        keep(&owed, stepped);
    }
    tried
}

/// Writes `stop` back, or drops it once the server no longer owes it.
fn keep(owed: &OwedStops, stop: MenuStop) {
    let mut stops = owed.stops.lock().unwrap_or_else(PoisonError::into_inner);
    match stop.server {
        ServerStop::Owed { .. } => {
            stops.insert(stop.key.clone(), stop);
        }
        ServerStop::Recorded | ServerStop::Refused | ServerStop::Resumed => {
            stops.remove(&stop.key);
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

/// `POST /calls/{id}/stop`, or `POST /sessions/{source}/{id}/stop` for a session the server
/// never listed, with the press time: ends the call with `user_stopped` at the press, or records
/// the Stop on a call that already ended. Returns every session the Stop ended, which may include
/// a tab that joined after the last read, or one a split moved into the next meeting.
async fn stop_on_server(
    server: &ServerClient,
    stop: &MenuStop,
) -> Result<Vec<String>, ServerError> {
    let path = match &stop.key {
        StopKey::Call { call_id } => format!("/calls/{call_id}/stop"),
        StopKey::Session { session_id } => {
            format!("/sessions/{}/{session_id}/stop", stop.source.as_str())
        }
    };
    let request = server
        .request(reqwest::Method::POST, &path)?
        .json(&StopBody {
            stopped_at: stop.pressed_at,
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

const fn route_of(key: &StopKey) -> StopRoute {
    match key {
        StopKey::Call { .. } => StopRoute::Call,
        StopKey::Session { .. } => StopRoute::Session,
    }
}

fn show(app: &AppHandle, stop: &MenuStop) {
    tray::update(app, Rebuild::WhenChanged, |state| {
        state.show_stop(stop.clone());
    });
}

pub(super) fn log_step(from: ServerStop, event: StopEvent, to: ServerStop) {
    tracing::info!(
        lifecycle.name = "server_stop",
        lifecycle.event = event.name(),
        lifecycle.from = from.name(),
        lifecycle.to = to.name(),
        "a menu Stop's server record moved"
    );
}

fn load(file: &Path) -> BTreeMap<StopKey, MenuStop> {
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
        .map(|stop| (stop.key.clone(), stop))
        .collect()
}

/// Writes `stops` whole through a temporary file, so a crash never leaves half a list. A
/// failed write keeps the Stops in memory: they are still delivered while the app runs.
fn save(file: &Path, stops: &BTreeMap<StopKey, MenuStop>) {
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
