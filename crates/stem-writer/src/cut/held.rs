//! `stop_cuts.json`: the user Stops a call folder is cut at, and the times its capture resumed.
//! The app writes it while a helper may still record, so it is a file of its own: the helper
//! writes `audio.json`. The stem cut reads it here; the video cut reads it through
//! [`held_cuts`]. Call finalize runs both before any step reads the folder, so a cut that could
//! not run when the capture closed still runs before the media is read.

use std::path::Path;
use std::time::Duration;

use jiff::Timestamp;
use serde::{Deserialize, Serialize};

use crate::manifest::replace_file;
use crate::{FolderLock, StemWriterError};

const CUTS_FILE_NAME: &str = "stop_cuts.json";

/// The Stops and resumes of one folder, each on the Mac's clock.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HeldCuts {
    stops: Vec<Timestamp>,
    resumes: Vec<Timestamp>,
}

impl HeldCuts {
    /// The Stop instants that cut a stem started at `started_at`. A Stop cuts each stem that
    /// started before the first resume after it: a later stem is the resume's, said after the
    /// user chose to record again.
    #[must_use]
    pub fn stops_cutting(&self, started_at: Timestamp) -> Vec<Timestamp> {
        self.stops
            .iter()
            .copied()
            .filter(|&stop| {
                let resumed_at = self.resumes.iter().copied().filter(|&at| at > stop).min();
                resumed_at.is_none_or(|resumed_at| started_at < resumed_at)
            })
            .collect()
    }

    /// Whether no Stop is held: most folders hold none.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.stops.is_empty()
    }
}

/// The app and the job host edit the file in turn, each under this lock: a read, change and
/// write that ran side by side would lose an entry. An edit is one small file write, so a
/// longer wait means the disk fails; the capture thread waits here before a resumed helper starts.
const EDIT_LOCK_FILE_NAME: &str = "stop_cuts.lock";
const EDIT_WAIT: Duration = Duration::from_secs(1);

/// Holds a cut of `folder` at `at`, the user Stop's instant on the Mac's clock.
///
/// # Errors
///
/// Fails when `stop_cuts.json` cannot be read or stored.
fn hold_cut(folder: &Path, at: Timestamp) -> Result<(), StemWriterError> {
    edit(folder, |held| {
        if !held.stops.contains(&at) {
            held.stops.push(at);
        }
    })
}

/// Records that the capture of `folder` resumes at `at`, before its helper starts: a Stop from
/// before it never cuts the resumed stems, even when the Stop reaches the app later.
///
/// # Errors
///
/// Fails when `stop_cuts.json` cannot be read or stored.
fn note_resume(folder: &Path, at: Timestamp) -> Result<(), StemWriterError> {
    edit(folder, |held| {
        if !held.resumes.contains(&at) {
            held.resumes.push(at);
        }
    })
}

/// What the owner did at a time `stop_cuts.json` keeps.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StopMark {
    /// A user Stop: media recorded after it is cut.
    Stop,
    /// Recording resumed: media recorded after it is kept, whatever Stop came before.
    Resume,
}

/// Writes `mark` at `at` to `folder`'s `stop_cuts.json`. The same mark written twice is one.
///
/// # Errors
///
/// Fails when `stop_cuts.json` cannot be read or stored.
pub fn hold_mark(folder: &Path, mark: StopMark, at: Timestamp) -> Result<(), StemWriterError> {
    match mark {
        StopMark::Stop => hold_cut(folder, at),
        StopMark::Resume => note_resume(folder, at),
    }
}

/// Every Stop and resume held for `folder`.
///
/// # Errors
///
/// Fails when `stop_cuts.json` cannot be read or parsed.
pub fn held_cuts(folder: &Path) -> Result<HeldCuts, StemWriterError> {
    match std::fs::read(folder.join(CUTS_FILE_NAME)) {
        Ok(bytes) => Ok(serde_json::from_slice(&bytes)?),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(HeldCuts::default()),
        Err(source) => Err(source.into()),
    }
}

fn edit(folder: &Path, change: impl FnOnce(&mut HeldCuts)) -> Result<(), StemWriterError> {
    let _turn =
        FolderLock::take_within(folder, EDIT_LOCK_FILE_NAME, EDIT_WAIT)?.ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                "another process held stop_cuts.lock for the whole wait",
            )
        })?;
    let before = held_cuts(folder)?;
    let mut held = before.clone();
    change(&mut held);
    if held == before {
        return Ok(());
    }
    replace_file(folder, CUTS_FILE_NAME, &serde_json::to_vec_pretty(&held)?)
}
