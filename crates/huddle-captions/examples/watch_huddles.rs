//! Prints the lines the reader sends from a live Slack huddle, in place of the outbox.
//!
//! Usage: `cargo run -p lifefs-huddle-captions --example watch_huddles -- <state file> [seconds]`
//!
//! The reader state is saved to `<state file>` after every batch and read back at start, so a
//! second run in the same huddle continues its seq. It runs until killed, or for `seconds`.
// The example exists to print to the terminal.
#![allow(clippy::print_stdout, clippy::print_stderr)]

use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

use lifefs_core::{CallAdmission, SourcePause};
use lifefs_huddle_captions::{
    CHANNEL_SECRET_LEN, ChannelKeys, Enqueued, HuddleId, LineOutbox, Notice, OutboxRefused,
    OutboxUnreadable, PendingUpload, ReaderState, Resume, StoppedHuddle, StoredHuddle, WatchPaths,
    WatchSettings,
};

struct PrintOutbox;

impl LineOutbox for PrintOutbox {
    fn enqueue(&self, upload: PendingUpload) -> Result<Enqueued, OutboxRefused> {
        let body = serde_json::to_string(&upload.body).map_err(|error| OutboxRefused {
            reason: error.to_string(),
        })?;
        println!("LINE {} {body}", upload.external_id);
        Ok(Enqueued::Stored)
    }

    // The example prints its lines and keeps none, so a resume continues from the state file.
    fn stored_lines(&self, _huddle_id: &HuddleId) -> Result<StoredHuddle, OutboxUnreadable> {
        Ok(StoredHuddle::default())
    }
}

fn main() {
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .init();
    let mut args = std::env::args_os().skip(1);
    let Some(state_file) = args.next().map(PathBuf::from) else {
        eprintln!("usage: watch_huddles <state file> [seconds]");
        std::process::exit(2);
    };
    let run_for = args
        .next()
        .and_then(|seconds| seconds.to_str()?.parse::<u64>().ok())
        .map(Duration::from_secs);
    let resume = std::fs::read_to_string(&state_file)
        .ok()
        .and_then(|text| serde_json::from_str::<ReaderState>(&text).ok());
    if let Some(state) = &resume {
        println!(
            "RESUME huddle {} after seq {}",
            state.huddle_id.as_str(),
            state.last_seq
        );
    }
    let (notices, received) = mpsc::channel();
    if !start_watcher(&state_file, resume, notices) {
        return;
    }
    follow(&state_file, &received, run_for);
}

fn start_watcher(state_file: &Path, resume: Option<ReaderState>, notices: Sender<Notice>) -> bool {
    let auto_start_captions = std::env::var_os("NO_AUTO_START").is_none();
    // A fixed secret, so a state file resumes across runs. The app keeps a random one.
    let Ok(channel_keys) = ChannelKeys::from_secret(&[7; CHANNEL_SECRET_LEN]) else {
        return false;
    };
    let started = lifefs_huddle_captions::spawn(
        WatchPaths {
            layout_override_dir: state_file.with_extension("layouts"),
            channel_keys,
        },
        move || WatchSettings {
            read_captions: true,
            auto_start_captions,
            pause: SourcePause::NEVER_PAUSED,
            stopped: StoppedHuddle::NoStop,
        },
        resume.map(|reader| Resume {
            reader,
            admission: CallAdmission::Record,
        }),
        PrintOutbox,
        move |notice| {
            // The receiver only closes when the example is exiting.
            if notices.send(notice).is_err() {
                tracing::debug!("the example stopped listening");
            }
        },
    );
    match started {
        Ok(Some(_)) => true,
        Ok(None) => {
            eprintln!("this OS has no huddle watcher");
            false
        }
        Err(error) => {
            eprintln!("could not start the watcher: {error}");
            false
        }
    }
}

/// Prints each notice and saves each state. Says "no huddle window" when none showed in 5 s.
fn follow(state_file: &Path, received: &Receiver<Notice>, run_for: Option<Duration>) {
    let began = Instant::now();
    let mut is_in_huddle = false;
    let mut has_printed_idle = false;
    loop {
        match received.recv_timeout(Duration::from_secs(1)) {
            Ok(Notice::StateAdvanced(state)) => save_state(state_file, &state),
            Ok(notice) => {
                match notice {
                    Notice::HuddleStarted { .. } | Notice::HuddleDeclined { .. } => {
                        is_in_huddle = true;
                    }
                    Notice::HuddleEnded { .. } => is_in_huddle = false,
                    Notice::PermissionMissing
                    | Notice::PermissionGranted
                    | Notice::HuddleWindowFound { .. }
                    | Notice::Health { .. }
                    | Notice::CaptionsRead { .. }
                    | Notice::OutboxRefused { .. }
                    | Notice::Problem { .. }
                    | Notice::StateAdvanced(_) => {}
                }
                println!("{notice:?}");
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
        if !is_in_huddle && !has_printed_idle && began.elapsed() >= Duration::from_secs(5) {
            println!("no huddle window");
            has_printed_idle = true;
        }
        if run_for.is_some_and(|limit| began.elapsed() >= limit) {
            return;
        }
    }
}

fn save_state(state_file: &Path, state: &ReaderState) {
    match serde_json::to_string(state) {
        Ok(text) => {
            if let Err(error) = std::fs::write(state_file, text) {
                eprintln!("could not save the state: {error}");
            }
        }
        Err(error) => eprintln!("could not encode the state: {error}"),
    }
}
