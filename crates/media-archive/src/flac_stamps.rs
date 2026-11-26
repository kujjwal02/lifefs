//! The FLAC copies this Mac proved and sent. A run that sends a stem as FLAC records the stem's
//! size and SHA-256 next to the FLAC's, and a later run reuses a FLAC that Drive lists only when
//! Drive's size and SHA-256 equal that record. Drive's app properties alone are no proof: any
//! client can set them. The file sits in the call folder, read and written only under the
//! folder's `archive.lock`, and holds checksums, never media.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use lifefs_core::{MediaPath, Sha256Hex};
use serde::{Deserialize, Serialize};

use crate::checksum::LocalStamp;
use crate::error::{ArchiveError, DriveError};

const FLAC_STAMPS_FILE_NAME: &str = ".archive-flac-stamps.json";

/// One proved FLAC: the stem it decodes to and the FLAC this run sent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct FlacStamp {
    stem_bytes: u64,
    stem_sha256: Sha256Hex,
    flac_bytes: u64,
    flac_sha256: Sha256Hex,
}

/// The proved FLACs of one call folder, by the stem's relative path.
pub(crate) struct FlacStamps {
    path: PathBuf,
    stamps: BTreeMap<MediaPath, FlacStamp>,
}

impl FlacStamps {
    /// The folder's record. An unreadable record counts as empty: each stem is then encoded
    /// and proved again, which costs a run and loses nothing.
    pub(crate) async fn open(folder: &Path) -> Self {
        let path = folder.join(FLAC_STAMPS_FILE_NAME);
        let stamps = tokio::fs::read(&path)
            .await
            .ok()
            .and_then(|text| serde_json::from_slice(&text).ok())
            .unwrap_or_default();
        Self { path, stamps }
    }

    /// The FLAC size and SHA-256 this Mac proved for the stem at `relative_path` with `stem`'s
    /// content.
    pub(crate) fn proved_flac(
        &self,
        relative_path: &MediaPath,
        stem: &LocalStamp,
    ) -> Option<LocalStamp> {
        self.stamps
            .get(relative_path)
            .filter(|stamp| stamp.stem_bytes == stem.bytes && stamp.stem_sha256 == stem.sha256)
            .map(|stamp| LocalStamp {
                bytes: stamp.flac_bytes,
                sha256: stamp.flac_sha256.clone(),
            })
    }

    /// Records that the FLAC `flac` of the stem `stem` was proved and sent.
    pub(crate) fn record(
        &mut self,
        relative_path: &MediaPath,
        stem: &LocalStamp,
        flac: &LocalStamp,
    ) -> Result<(), ArchiveError> {
        let stamp = FlacStamp {
            stem_bytes: stem.bytes,
            stem_sha256: stem.sha256.clone(),
            flac_bytes: flac.bytes,
            flac_sha256: flac.sha256.clone(),
        };
        if self.stamps.get(relative_path) == Some(&stamp) {
            return Ok(());
        }
        self.stamps.insert(relative_path.clone(), stamp);
        let text = serde_json::to_vec(&self.stamps).map_err(|error| DriveError::Other {
            message: format!("the FLAC stamps could not be written: {error}"),
        })?;
        std::fs::write(&self.path, text).map_err(ArchiveError::local_file(&self.path))
    }
}
