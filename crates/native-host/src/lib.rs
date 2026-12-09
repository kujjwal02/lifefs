// Adapted from meeting-capture's `crates/native-host` (MIT), itself adapted from Anarlog's
// `chrome-native-host` (MIT, 6fd155a). Copyright notices are in the repository LICENSE.
//! Host mode for the lifefs Meet extension. Chrome starts the app binary with the extension's
//! origin as its first argument and the desktop calls `run`, which never starts Tauri. Stdout
//! carries frames to Chrome, so nothing else in the process may write to it.
//!
//! The host writes each call event into the outbox file and acks it only after the commit
//! (decision 8). The drainer in the app uploads from there. The host needs no running app.

mod call_status;
mod caption_counters;
mod caption_events;
mod click_request;
mod continuation;
mod event;
mod extension_folder;
mod frame_reader;
pub mod frames;
mod gate;
mod last_logged;
mod meet_lines;
pub mod message;
mod port;
mod presence;
mod relay;
mod serve;
mod session_join;
mod settings;
mod video;

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use directories::BaseDirs;
use lifefs_outbox::Outbox;

pub use call_status::{
    CaptionSourceWord, MeetCallStatus, ProblemStatus, PublishedCall, PublishedCalls, StatusWord,
    publish as publish_call_status,
};
pub use event::carries_content;
pub use extension_folder::{EXTENSION_FOLDER, folder_version};
pub use presence::{ExtensionPresence, extension_presence};
pub use serve::{HostError, serve};

/// The native messaging host name the extension connects to.
pub const HOST_NAME: &str = "app.lifefs.host";

// A macro, because `concat!` takes literals only and the origin is built from the id.
macro_rules! extension_id {
    () => {
        "cgificjpdmkmkalgdmikmpfncgmgcflm"
    };
}

/// The extension's id. The `key` in the extension's manifest pins it.
pub const EXTENSION_ID: &str = extension_id!();

/// The only origin allowed to start the host.
pub const EXTENSION_ORIGIN: &str = concat!("chrome-extension://", extension_id!(), "/");

/// The folder holding `outbox.sqlite` and `settings.json`. `LIFEFS_DATA_DIR` overrides it for
/// dev and live runs.
pub const DATA_DIR_VARIABLE: &str = "LIFEFS_DATA_DIR";

/// The installed desktop app's bundle identifier. The data folder is named after it, so the host
/// and the app's drainer share one outbox file.
pub const APP_IDENTIFIER: &str = "app.lifefs.desktop";

const OUTBOX_FILE: &str = "outbox.sqlite";

/// Whether the process was started by a browser as a native messaging host, from its first
/// argument.
#[must_use]
pub fn is_host_mode(first_argument: Option<&str>) -> bool {
    first_argument.is_some_and(|argument| argument.starts_with("chrome-extension://"))
}

/// Serves Chrome's stdio until Chrome closes the port.
#[must_use]
pub fn run() -> ExitCode {
    let Some(data_dir) = data_dir() else {
        tracing::error!("no data folder: the OS reports no home folder");
        return ExitCode::FAILURE;
    };
    // Dev tools have no app folders; the installed app passes its own through `run_in`.
    run_in(&data_dir, &data_dir.join("dumps"))
}

/// As `run`, with the data folder and the telemetry dump folder given.
#[must_use]
pub fn run_in(data_dir: &Path, dump_dir: &Path) -> ExitCode {
    match serve_stdio(data_dir, dump_dir) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            tracing::error!(exception.message = %error, "host stopped");
            ExitCode::FAILURE
        }
    }
}

fn serve_stdio(data_dir: &Path, dump_dir: &Path) -> Result<(), HostError> {
    let outbox = Outbox::open(&data_dir.join(OUTBOX_FILE))?;
    serve(
        std::io::stdin(),
        &mut std::io::stdout().lock(),
        &outbox,
        data_dir,
        dump_dir,
    )
}

fn data_dir() -> Option<PathBuf> {
    if let Some(folder) = std::env::var_os(DATA_DIR_VARIABLE) {
        return Some(PathBuf::from(folder));
    }
    BaseDirs::new().map(|dirs| dirs.data_dir().join(APP_IDENTIFIER))
}
