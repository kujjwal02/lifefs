//! `stop_cuts.json`: the user Stops a call folder is cut at. The app writes it while a helper
//! may still record, so it is a file of its own: the helper writes `audio.json`. Each repair
//! applies it under the folder lock, and every reader of the folder repairs it first, so a cut
//! that could not run when the capture closed still runs before the audio is read.

use std::path::Path;
use std::sync::{Mutex, PoisonError};

use jiff::Timestamp;
use serde::{Deserialize, Serialize};

use crate::StemWriterError;
use crate::manifest::replace_file;

pub const CUTS_FILE_NAME: &str = "stop_cuts.json";

/// One user Stop the folder is cut at.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct HeldCut {
    /// The Stop, on the Mac's clock.
    pub at: Timestamp,
    /// When the capture closed after the Stop. A stem that started at or after it belongs to a
    /// later resume and is never cut. `None` while a helper may still open a segment.
    pub closed_at: Option<Timestamp>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct HeldCuts {
    cuts: Vec<HeldCut>,
}

/// The app's threads edit the file in turn: a read, change and write that ran side by side
/// would lose a cut.
static EDITS: Mutex<()> = Mutex::new(());

/// Holds a cut of `folder` at `at` until the capture closes. An open cut already held keeps the
/// earlier Stop.
///
/// # Errors
///
/// Fails when `stop_cuts.json` cannot be read or stored.
pub fn hold_cut(folder: &Path, at: Timestamp) -> Result<(), StemWriterError> {
    edit(folder, |cuts| {
        match cuts.iter_mut().find(|cut| cut.closed_at.is_none()) {
            Some(open) => open.at = open.at.min(at),
            None => cuts.push(HeldCut {
                at,
                closed_at: None,
            }),
        }
    })
}

/// Closes each open cut at `closed_at`: no helper writes the folder, and a segment that starts
/// later is a resume's.
///
/// # Errors
///
/// Fails when `stop_cuts.json` cannot be read or stored.
pub fn close_held_cuts(folder: &Path, closed_at: Timestamp) -> Result<(), StemWriterError> {
    edit(folder, |cuts| {
        for cut in cuts.iter_mut().filter(|cut| cut.closed_at.is_none()) {
            cut.closed_at = Some(closed_at);
        }
    })
}

/// Every cut held for `folder`.
pub(crate) fn held_cuts(folder: &Path) -> Result<Vec<HeldCut>, StemWriterError> {
    match std::fs::read(folder.join(CUTS_FILE_NAME)) {
        Ok(bytes) => Ok(serde_json::from_slice::<HeldCuts>(&bytes)?.cuts),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(source) => Err(source.into()),
    }
}

fn edit(folder: &Path, change: impl FnOnce(&mut Vec<HeldCut>)) -> Result<(), StemWriterError> {
    let _turn = EDITS.lock().unwrap_or_else(PoisonError::into_inner);
    let before = held_cuts(folder)?;
    let mut cuts = before.clone();
    change(&mut cuts);
    if cuts == before {
        return Ok(());
    }
    let bytes = serde_json::to_vec_pretty(&HeldCuts { cuts })?;
    replace_file(folder, CUTS_FILE_NAME, &bytes)
}
