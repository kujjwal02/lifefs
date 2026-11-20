//! Which call folder a session's tab video goes into: the newest one the supervisor made for the
//! meeting code, `<call key>-<UTC start as YYYYMMDDTHHMMSSZ>`, unless it predates the call. Each
//! fragment pairs with the audio segment the folder's `audio.json` lists last, and logs the call
//! under the id the audio logs it under, so no line names the meeting code.

use std::path::{Path, PathBuf};

use jiff::Timestamp;
use lifefs_core::CallKey;
use video_capture::{AudioPairing, FolderAudio, TabVideoWriter};

use super::TabVideoError;

/// The length of the `YYYYMMDDTHHMMSSZ` stamp that ends a call folder's name.
const START_STAMP_CHARS: usize = 16;

/// How much earlier than the call's start a call folder may start and still be the call's: the
/// supervisor starts after the tab's `call_started`, so only clock steps put it earlier. A Meet
/// code comes back with every meeting of a series, so an older folder is an earlier call's.
const FOLDER_START_TOLERANCE: jiff::SignedDuration = jiff::SignedDuration::from_mins(1);

/// The call folder a session's video goes into.
pub(super) struct FolderWanted<'a> {
    pub(super) calls_dir: &'a Path,
    pub(super) meeting_code: &'a str,
    pub(super) call_started_at: Option<Timestamp>,
}

pub(super) fn open_writer(
    wanted: &FolderWanted,
) -> Result<(Box<TabVideoWriter>, PairedAudio), TabVideoError> {
    // The code becomes a path part, so it passes the same check as the supervisor's call key.
    let call_key = CallKey::parse(wanted.meeting_code).map_err(|_| TabVideoError::MeetingCode)?;
    let (folder, started_at) = newest_call_folder(wanted.calls_dir, call_key.as_str())?;
    // An earlier meeting of the same series left this folder; this call's is not made yet.
    if wanted
        .call_started_at
        .is_some_and(|call_start| started_at < call_start - FOLDER_START_TOLERANCE)
    {
        return Err(TabVideoError::NoCallFolder);
    }
    // Until the audio starts there is no segment to pair with, so the fragments wait as they do
    // for a folder not made yet.
    let Some(audio) = FolderAudio::read(&folder)? else {
        return Err(TabVideoError::NoAudioSegment);
    };
    let writer = Box::new(TabVideoWriter::new(&folder, &audio.log_id));
    Ok((
        writer,
        PairedAudio {
            folder,
            pairing: audio.pairing,
            read: ManifestRead::Reading,
        },
    ))
}

/// The audio segment a writing session pairs its fragments with, and the folder it lives in.
pub(super) struct PairedAudio {
    folder: PathBuf,
    pairing: AudioPairing,
    read: ManifestRead,
}

/// Whether the last read of `audio.json` failed, so a lasting failure warns once, not per
/// fragment.
#[derive(Clone, Copy)]
enum ManifestRead {
    Reading,
    Failing,
}

impl PairedAudio {
    /// The pairing the writer opened with, read when `open_writer` ran.
    pub(super) const fn opened(&self) -> AudioPairing {
        self.pairing
    }

    /// The pairing for the next fragment. A pause and resume of the call's audio starts a new
    /// segment and rewrites `audio.json`, and the pairing is read once per fragment so the
    /// fragments after a resume follow the new segment. The file is small and replaced by
    /// rename, so a read never sees half a write. A read that fails, or a newest segment with
    /// no clock yet, keeps the last pairing.
    pub(super) fn current(&mut self) -> AudioPairing {
        match FolderAudio::read(&self.folder) {
            Ok(Some(audio)) => {
                self.pairing = audio.pairing;
                self.read = ManifestRead::Reading;
            }
            Ok(None) => self.read = ManifestRead::Reading,
            Err(error) => {
                match self.read {
                    ManifestRead::Reading => tracing::warn!(
                        error.kind = "native_host.audio_manifest_unreadable",
                        exception.message = %error,
                        "audio.json did not read; the tab video keeps its last audio pairing"
                    ),
                    ManifestRead::Failing => {}
                }
                self.read = ManifestRead::Failing;
            }
        }
        self.pairing
    }
}

/// The newest folder named `<call_key>-<start stamp>`, with the start the stamp names.
fn newest_call_folder(
    calls_dir: &Path,
    call_key: &str,
) -> Result<(PathBuf, Timestamp), TabVideoError> {
    let prefix = format!("{call_key}-");
    let mut newest: Option<(String, Timestamp)> = None;
    for entry in std::fs::read_dir(calls_dir).map_err(TabVideoError::ListCalls)? {
        let name = entry.map_err(TabVideoError::ListCalls)?.file_name();
        let Some(name) = name.to_str() else { continue };
        let Some(started_at) = name.strip_prefix(&prefix).and_then(start_of_stamp) else {
            continue;
        };
        if newest.as_ref().is_none_or(|(_, at)| started_at > *at) {
            newest = Some((name.to_owned(), started_at));
        }
    }
    newest
        .map(|(name, started_at)| (calls_dir.join(name), started_at))
        .ok_or(TabVideoError::NoCallFolder)
}

/// Reads `YYYYMMDDTHHMMSSZ`. Any other text is not a call folder's stamp.
fn start_of_stamp(stamp: &str) -> Option<Timestamp> {
    if stamp.len() != START_STAMP_CHARS || !stamp.is_ascii() {
        return None;
    }
    let iso = format!(
        "{}-{}-{}T{}:{}:{}Z",
        stamp.get(0..4)?,
        stamp.get(4..6)?,
        stamp.get(6..8)?,
        stamp.get(9..11)?,
        stamp.get(11..13)?,
        stamp.get(13..15)?,
    );
    iso.parse().ok()
}
