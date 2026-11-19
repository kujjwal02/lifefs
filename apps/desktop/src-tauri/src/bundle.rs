//! The inspector's debug bundle: a folder with the ids, states, transitions and error kinds the
//! inspector shows, and the tail of the desktop's own log. Neither holds content: the inspector
//! reads no titles or lines, and log fields come from the telemetry registry.

use std::fs;
use std::io::{Read as _, Seek as _, SeekFrom};
use std::path::Path;

use tauri::{AppHandle, State};
use tauri_plugin_opener::OpenerExt as _;

use crate::commands::CommandError;
use crate::state::DesktopState;

/// The last part of the newest log file the bundle keeps.
const LOG_TAIL_BYTES: u64 = 512 * 1024;
const LOG_TAIL_LINES: usize = 500;

/// Writes `state.json` and `desktop.log` into a new folder under `bundles/` in the data folder,
/// opens it in Finder and returns its path. `state_json` is the inspector's own snapshot.
#[tauri::command]
#[specta::specta]
#[allow(clippy::needless_pass_by_value)]
pub fn write_debug_bundle(
    app: AppHandle,
    state: State<'_, DesktopState>,
    state_json: String,
) -> Result<String, CommandError> {
    let snapshot: serde_json::Value = serde_json::from_str(&state_json).map_err(|_| {
        CommandError::new("The inspector's snapshot is not JSON. Reopen the inspector.")
    })?;
    let stamp = jiff::Timestamp::now()
        .strftime("%Y%m%dT%H%M%SZ")
        .to_string();
    let folder = state.dirs().data_dir().join("bundles").join(stamp);
    let failed = |what: &str| CommandError::new(format!("Could not write the bundle: {what}."));
    fs::create_dir_all(&folder).map_err(|_| failed("the folder cannot be created"))?;
    let pretty = serde_json::to_string_pretty(&snapshot)
        .map_err(|_| failed("the snapshot cannot be written"))?;
    fs::write(folder.join("state.json"), pretty)
        .map_err(|_| failed("state.json cannot be written"))?;
    let tail = newest_log_tail(&state.dirs().logs());
    fs::write(folder.join("desktop.log"), tail)
        .map_err(|_| failed("desktop.log cannot be written"))?;
    app.opener()
        .open_path(folder.display().to_string(), None::<&str>)
        .map_err(|_| CommandError::new("Finder could not open the bundle folder."))?;
    tracing::info!("debug bundle written");
    Ok(folder.display().to_string())
}

/// The last lines of the newest file in `logs`, or an empty text when there is none.
fn newest_log_tail(logs: &Path) -> String {
    let newest = fs::read_dir(logs)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_file()))
        .filter_map(|entry| Some((entry.metadata().ok()?.modified().ok()?, entry.path())))
        .max_by_key(|(modified, _)| *modified);
    let Some((_, path)) = newest else {
        return String::new();
    };
    read_tail(&path).unwrap_or_default()
}

fn read_tail(path: &Path) -> std::io::Result<String> {
    let mut file = fs::File::open(path)?;
    let length = file.metadata()?.len();
    let start = length.saturating_sub(LOG_TAIL_BYTES);
    file.seek(SeekFrom::Start(start))?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)?;
    let text = String::from_utf8_lossy(&bytes);
    // A cut at `start` leaves half a line at the top.
    let whole = if start > 0 {
        text.split_once('\n').map_or("", |(_, rest)| rest)
    } else {
        &text
    };
    let mut kept: Vec<&str> = whole.lines().rev().take(LOG_TAIL_LINES).collect();
    kept.reverse();
    Ok(kept.join("\n"))
}
