//! The media manifest of a finalized call folder: `call.mp4`, every original stem and the
//! finalize record, each with its length and SHA-256, so the archive and the server can verify
//! a copy without the files.

use std::fmt::Write as _;
use std::fs::File;
use std::io::Read as _;
use std::path::Path;

use lifefs_core::call_media::{MediaFile, MediaManifest, MediaRole, VideoPresence};
use sha2::{Digest as _, Sha256};
use stem_timing::Stem;
use stem_writer::AudioManifest;
use video_capture::{VideoManifest, VideoSource};

use crate::outcome::Mp4Summary;
use crate::plan::CallTimeline;
use crate::record::FINALIZE_RECORD_FILE_NAME;
use crate::{FinalizeError, OUTPUT_FILE_NAME};

/// A long call's `call.mp4` runs to gigabytes, so files are hashed in blocks of this size.
const HASH_BLOCK_BYTES: usize = 1 << 20;

/// Whose video `call.mp4` holds: the source of the first placed part. A call records from one
/// source, so the first part speaks for all.
pub(crate) fn video_presence(
    folder: &Path,
    timeline: &CallTimeline,
) -> Result<VideoPresence, FinalizeError> {
    let Some(first_part) = timeline.parts.first() else {
        return Ok(VideoPresence::None);
    };
    let video = VideoManifest::load_or_new(folder)?;
    let source = video
        .segments
        .iter()
        .find(|segment| segment.number == first_part.segment)
        .map(|segment| segment.source);
    Ok(match source {
        Some(VideoSource::Window) => VideoPresence::Window,
        Some(VideoSource::MeetTab) => VideoPresence::Tab,
        // The plan placed a part of this segment, so the manifest listed it a moment ago.
        None => VideoPresence::None,
    })
}

/// Lists the written `call.mp4`, each stem file the audio manifest names and the finalize
/// record. Runs after the record is written, so its hash is of the finished record.
pub(crate) fn media_manifest(
    folder: &Path,
    summary: &Mp4Summary,
    video: VideoPresence,
) -> Result<MediaManifest, FinalizeError> {
    let call_file_role = match video {
        VideoPresence::None => MediaRole::MixedAudio,
        VideoPresence::Window | VideoPresence::Tab => MediaRole::CallVideo,
    };
    let mut files = vec![media_file(folder, OUTPUT_FILE_NAME, call_file_role)?];
    if folder.join(stem_writer::MANIFEST_FILE_NAME).exists() {
        let audio = AudioManifest::load(folder)?;
        for stem in audio.segments.iter().flat_map(|segment| &segment.stems) {
            // A segment that never got a sample may have no file; it has nothing to list.
            if !folder.join(&stem.file).exists() {
                continue;
            }
            let role = match stem.stem {
                Stem::Mic => MediaRole::LocalStem,
                Stem::Remote => MediaRole::RemoteStem,
            };
            files.push(media_file(folder, &stem.file, role)?);
        }
    }
    files.push(media_file(
        folder,
        FINALIZE_RECORD_FILE_NAME,
        MediaRole::FinalizeRecord,
    )?);
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "a call length in ms is positive and far below 2^64"
    )]
    let duration_ms = summary.length_ms.round() as u64;
    Ok(MediaManifest {
        files,
        duration_ms,
        video,
    })
}

fn media_file(
    folder: &Path,
    relative_path: &str,
    role: MediaRole,
) -> Result<MediaFile, FinalizeError> {
    let path = folder.join(relative_path);
    let io_error = |source| FinalizeError::Io {
        path: path.clone(),
        source,
    };
    let mut file = File::open(&path).map_err(io_error)?;
    let mut hasher = Sha256::new();
    let mut block = vec![0_u8; HASH_BLOCK_BYTES];
    let mut bytes = 0_u64;
    loop {
        let read_bytes = file.read(&mut block).map_err(io_error)?;
        if read_bytes == 0 {
            break;
        }
        hasher.update(block.get(..read_bytes).unwrap_or_default());
        bytes += read_bytes as u64;
    }
    let sha256 = hasher
        .finalize()
        .iter()
        .fold(String::new(), |mut hex, byte| {
            // Writing to a `String` cannot fail.
            let _infallible = write!(hex, "{byte:02x}");
            hex
        });
    Ok(MediaFile {
        role,
        relative_path: relative_path.to_owned(),
        bytes,
        sha256,
    })
}
