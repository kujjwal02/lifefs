//! The FLAC copy of a WAV stem for an archive, a receipt check or a restore: which files get
//! one, its name at Drive, the staged files it passes through, and the codec run off the async
//! runtime. From mc `crates/pipeline/src/archive/mod.rs:4-7` at 9ea7e3a, where mc replaced the
//! local stem with the FLAC; here the local stem stays WAV and the FLAC is a staged file.
//!
//! A staged file lives in the call folder beside its stem, under a dot name with the suffix of
//! the run that made it. Each run removes its staged file before it returns, and removes one a
//! killed run left before it writes a new one.

use std::path::{Path, PathBuf};

use lifefs_core::{MediaFile, MediaRole, Sha256Hex};

use crate::checksum::LocalStamp;
use crate::error::ArchiveError;
use crate::flac::{self, FlacError};

const WAV_ENDING: &str = ".wav";
const FLAC_ENDING: &str = ".flac";

/// Which run a staged FLAC belongs to.
#[derive(Debug, Clone, Copy)]
pub(crate) enum StagedFor {
    /// The archive run encodes into it and uploads it.
    Upload,
    /// A receipt is built again: the Drive copy is downloaded into it and decoded.
    Check,
    /// A restore downloads the Drive copy into it and decodes it.
    Restore,
}

impl StagedFor {
    const fn suffix(self) -> &'static str {
        match self {
            Self::Upload => ".archiving",
            Self::Check => ".checking",
            Self::Restore => ".restoring",
        }
    }
}

/// Whether the archive sends `file` as FLAC: a stem with a WAV name. The encoder still refuses
/// a file whose header is not the stem writer's.
pub(crate) fn is_flac_candidate(file: &MediaFile) -> bool {
    let is_stem = match file.role {
        MediaRole::LocalStem | MediaRole::RemoteStem => true,
        MediaRole::CallVideo
        | MediaRole::MixedAudio
        | MediaRole::FinalizeRecord
        | MediaRole::VideoFragment
        | MediaRole::AudioManifest
        | MediaRole::VideoManifest => false,
    };
    is_stem && file.relative_path.parts().1.ends_with(WAV_ENDING)
}

/// `001-mic.wav` is `001-mic.flac` at Drive.
pub(crate) fn flac_name(wav_name: &str) -> String {
    let stem_name = wav_name.strip_suffix(WAV_ENDING).unwrap_or(wav_name);
    format!("{stem_name}{FLAC_ENDING}")
}

/// The staged FLAC of the stem at `wav_path`: `.001-mic.flac.archiving` beside it.
pub(crate) fn staged_flac_path(wav_path: &Path, staged_for: StagedFor) -> PathBuf {
    let wav_name = wav_path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    wav_path.with_file_name(format!(".{}{}", flac_name(&wav_name), staged_for.suffix()))
}

/// Removes a staged file; one that is gone already is no error.
pub(crate) async fn remove_staged(staged: &Path) -> Result<(), ArchiveError> {
    match tokio::fs::remove_file(staged).await {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(ArchiveError::local_file(staged)(error)),
    }
}

/// Encodes the stem at `wav_path` into `staged`, decodes `staged` again, and returns the
/// FLAC's size and SHA-256 when the decode gives `bytes` and `sha256`, the manifest's. `None`
/// when the file is no stem the stem writer wrote, the codec failed, or the decode gave other
/// bytes: the caller then sends the file as it is, and that upload reports a local file that
/// differs from the manifest.
///
/// # Errors
/// [`ArchiveError::LocalFile`] when a file cannot be read or written.
pub(crate) async fn encode_verified(
    wav_path: &Path,
    staged: &Path,
    bytes: u64,
    sha256: &Sha256Hex,
) -> Result<Option<LocalStamp>, ArchiveError> {
    let encoded = {
        let stem_path = wav_path.to_owned();
        let staged = staged.to_owned();
        off_runtime(wav_path, move || {
            flac::encode_stem(&stem_path, &staged)?;
            flac::decoded_stamp(&staged)
        })
        .await?
    };
    let Some(decoded) = encoded else {
        return Ok(None);
    };
    if decoded.bytes != bytes || decoded.sha256 != *sha256 {
        log_no_flac_copy("archive.flac_decode_differs");
        return Ok(None);
    }
    crate::checksum::local_stamp(staged).await.map(Some)
}

/// The size and SHA-256 of the WAV that the FLAC at `flac_path` decodes to; `None` when it
/// does not decode to a stem.
///
/// # Errors
/// [`ArchiveError::LocalFile`] when the file cannot be read.
pub(crate) async fn decoded_stamp(flac_path: &Path) -> Result<Option<LocalStamp>, ArchiveError> {
    let owned_path = flac_path.to_owned();
    off_runtime(flac_path, move || flac::decoded_stamp(&owned_path)).await
}

/// Decodes the FLAC at `flac_path` into the file at `wav_path`, which the caller created, and
/// returns the size and SHA-256 of the WAV written; `None` when the FLAC does not decode to a
/// stem.
///
/// # Errors
/// [`ArchiveError::LocalFile`] when a file cannot be read or written.
pub(crate) async fn decode_into(
    flac_path: &Path,
    wav_path: &Path,
) -> Result<Option<LocalStamp>, ArchiveError> {
    let owned_flac_path = flac_path.to_owned();
    let owned_wav_path = wav_path.to_owned();
    off_runtime(wav_path, move || {
        flac::decode_stem_into(&owned_flac_path, &owned_wav_path)
    })
    .await
}

/// Runs the codec on a blocking thread: an hour of stem takes seconds of one core. A file that
/// is no stem and a codec failure are `None`; only a file fault is an error. `stem_path` names
/// the stem in the error of a codec thread that panicked or was cancelled.
async fn off_runtime(
    stem_path: &Path,
    codec_run: impl FnOnce() -> Result<LocalStamp, FlacError> + Send + 'static,
) -> Result<Option<LocalStamp>, ArchiveError> {
    let ran = tokio::task::spawn_blocking(codec_run)
        .await
        .map_err(|join_error| ArchiveError::LocalFile {
            path: stem_path.to_owned(),
            source: std::io::Error::other(join_error),
        })?;
    match ran {
        Ok(stamp) => Ok(Some(stamp)),
        Err(FlacError::Io { path, source }) => Err(ArchiveError::LocalFile { path, source }),
        Err(error @ (FlacError::NotAStem | FlacError::Codec { .. })) => {
            log_no_flac_copy(error.kind());
            Ok(None)
        }
    }
}

fn log_no_flac_copy(kind: &'static str) {
    tracing::warn!(
        error.kind = kind,
        "a FLAC codec run did not give the stem back; no FLAC copy counts for it"
    );
}
