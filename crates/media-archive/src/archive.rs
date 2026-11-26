//! Upload of one finalized call folder. From mc `crates/pipeline/src/archive/mod.rs`, without
//! the `drive.json` state: the caller owns the `CallMedia` state. A WAV stem goes up as FLAC
//! (`flac_copy`); the local stem is only read.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use lifefs_core::{DriveFileId, MediaFile, MediaManifest, MediaPath, MediaRole, Sha256Hex};

use crate::checksum::LocalStamp;
use crate::drive::DriveClient;
use crate::drive_files::RemoteFile;
use crate::error::{ArchiveError, DriveError};
use crate::flac_copy::{
    StagedFor, encode_verified, flac_name, is_flac_candidate, remove_staged, staged_flac_path,
};
use crate::flac_stamps::FlacStamps;
use crate::lock::ArchiveLock;
use crate::receipt::{ArchiveReceipt, ArchivedFile, DriveForm};
use crate::sessions::SessionBook;
use crate::upload::{SourceStamp, UploadFile};
use crate::verify::verify_call;

/// Uploads every file of `manifest` from `folder` into one Drive folder, then lists that folder
/// and checks the size and SHA-256 Drive reports for each file against the receipt. A WAV stem
/// is sent as FLAC: the run encodes it into a staged file, decodes that file again, and sends it
/// only when the decode has the manifest's size and SHA-256, so the receipt's FLAC checksum
/// stands for the stem's bytes. A stem with no such FLAC is sent as it is. Local files are only
/// read. A file that Drive already holds with the manifest's content is not sent
/// again, and a send cut off by a killed run goes on from the bytes Drive holds, so a failed run
/// can be repeated. The receipt covers the manifest's files only, not other files in `folder`.
///
/// # Errors
/// [`ArchiveError`] when the manifest lists no call video and no mixed audio (an empty manifest
/// included), another run holds the folder (`Busy`), a local file differs from the manifest,
/// Drive refuses a request, or a copy at Drive differs from the manifest. No receipt means the
/// archive is not verified.
pub async fn archive_call(
    folder: &Path,
    manifest: &MediaManifest,
    drive: &DriveClient,
) -> Result<ArchiveReceipt, ArchiveError> {
    require_call_media(manifest)?;
    let _lock = ArchiveLock::take(folder)?;
    let call_folder_name = folder
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| DriveError::Other {
            message: "the call folder has no readable name".to_owned(),
        })?;
    let drive_folder_id = drive.ensure_call_folder(call_folder_name).await?;
    let mut run = ArchiveRun {
        folder,
        drive_folder_id: &drive_folder_id,
        drive,
        sessions: SessionBook::open(folder).await,
        flac_stamps: FlacStamps::open(folder).await,
        held: BTreeMap::new(),
    };
    let mut files = Vec::with_capacity(manifest.files.len());
    for file in &manifest.files {
        files.push(run.archive_file(file).await?);
    }
    run.sessions.clear()?;
    let receipt = ArchiveReceipt {
        drive_folder_id,
        drive_account: Some(drive.account().clone()),
        files,
    };
    // The check rests on what Drive stores after the whole run, not on upload replies: a file
    // moved or trashed during a long run fails it.
    verify_call(manifest, &receipt, drive).await?;
    Ok(receipt)
}

/// One archive run under the folder lock.
struct ArchiveRun<'run> {
    folder: &'run Path,
    drive_folder_id: &'run DriveFileId,
    drive: &'run DriveClient,
    sessions: SessionBook,
    flac_stamps: FlacStamps,
    /// What each Drive folder held when the run first looked, by folder id.
    held: BTreeMap<DriveFileId, Vec<RemoteFile>>,
}

impl ArchiveRun<'_> {
    async fn archive_file(&mut self, file: &MediaFile) -> Result<ArchivedFile, ArchiveError> {
        let (parent_names, name) = file.relative_path.parts();
        let mut parent = self.drive_folder_id.clone();
        for parent_name in parent_names {
            parent = self.drive.ensure_folder(parent_name, &parent).await?;
        }
        if !self.held.contains_key(&parent) {
            let held = self.drive.children(&parent).await?;
            self.held.insert(parent.clone(), held);
        }
        // Any copy of the name with the manifest's content will do: a retry after a lost reply
        // reuses it instead of sending one more full copy.
        let reused = self.held_copy(&parent, name, file.bytes, &file.sha256);
        if let Some(drive_file_id) = reused {
            self.sessions.finish(&file.relative_path)?;
            return Ok(archived(file, drive_file_id, DriveForm::Original));
        }
        if is_flac_candidate(file) {
            let held_flac = self.held_flac(&parent, file);
            if let Some((drive_file_id, drive_form)) = held_flac {
                self.sessions.finish(&file.relative_path)?;
                return Ok(archived(file, drive_file_id, drive_form));
            }
        }
        if is_flac_candidate(file)
            && let Some(sent_as_flac) = self.archive_stem_as_flac(file, &parent).await?
        {
            return Ok(sent_as_flac);
        }
        let upload = UploadFile {
            local_path: &local_path(self.folder, &file.relative_path),
            relative_path: &file.relative_path,
            name,
            parent: &parent,
            role: file.role,
            bytes: file.bytes,
            sha256: &file.sha256,
            flac_of: None,
        };
        let drive_file_id = self.drive.upload(&upload, &mut self.sessions).await?.id;
        Ok(archived(file, drive_file_id, DriveForm::Original))
    }

    /// The Drive file `name` in `parent` that held `bytes` and `sha256` when the run first
    /// looked.
    fn held_copy(
        &self,
        parent: &DriveFileId,
        name: &str,
        bytes: u64,
        sha256: &Sha256Hex,
    ) -> Option<DriveFileId> {
        self.held
            .get(parent)?
            .iter()
            .find(|held| held.name == name && held.has_content(bytes, sha256))
            .map(|held| held.id.clone())
    }

    /// The FLAC of stem `file` that Drive held when the run first looked, with the size and
    /// SHA-256 of a FLAC an earlier run on this Mac decoded back to the stem and sent. It saves
    /// the encode and the upload of a stem a failed run already sent. The receipt takes the
    /// local record's checksum, so `verify_call` compares Drive with a FLAC this Mac proved. A
    /// stem with no record is encoded and proved again.
    fn held_flac(
        &self,
        parent: &DriveFileId,
        file: &MediaFile,
    ) -> Option<(DriveFileId, DriveForm)> {
        let stem = LocalStamp {
            bytes: file.bytes,
            sha256: file.sha256.clone(),
        };
        let proved = self.flac_stamps.proved_flac(&file.relative_path, &stem)?;
        let name = flac_name(file.relative_path.parts().1);
        let held = self.held_copy(parent, &name, proved.bytes, &proved.sha256)?;
        let drive_form = DriveForm::Flac {
            bytes: proved.bytes,
            sha256: proved.sha256,
        };
        Some((held, drive_form))
    }

    /// Sends the stem `file` as FLAC; `None` when no FLAC decodes back to it. The staged FLAC
    /// is gone when this returns, so a failed run leaves no second copy of the audio.
    async fn archive_stem_as_flac(
        &mut self,
        file: &MediaFile,
        parent: &DriveFileId,
    ) -> Result<Option<ArchivedFile>, ArchiveError> {
        let wav_path = local_path(self.folder, &file.relative_path);
        let staged = staged_flac_path(&wav_path, StagedFor::Upload);
        let sent = self
            .send_staged_flac(file, parent, &wav_path, &staged)
            .await;
        let removed = remove_staged(&staged).await;
        let sent = sent?;
        removed?;
        Ok(sent)
    }

    async fn send_staged_flac(
        &mut self,
        file: &MediaFile,
        parent: &DriveFileId,
        wav_path: &Path,
        staged: &Path,
    ) -> Result<Option<ArchivedFile>, ArchiveError> {
        let Some(flac) = encode_verified(wav_path, staged, file.bytes, &file.sha256).await? else {
            return Ok(None);
        };
        let name = flac_name(file.relative_path.parts().1);
        // The encoder gives the same bytes for the same stem, so a retry finds the copy a lost
        // reply left, and a saved session of the same FLAC goes on.
        let reused = self.held_copy(parent, &name, flac.bytes, &flac.sha256);
        let drive_file_id = if let Some(id) = reused {
            self.sessions.finish(&file.relative_path)?;
            id
        } else {
            let upload = UploadFile {
                local_path: staged,
                relative_path: &file.relative_path,
                name: &name,
                parent,
                role: file.role,
                bytes: flac.bytes,
                sha256: &flac.sha256,
                flac_of: Some(SourceStamp {
                    bytes: file.bytes,
                    sha256: &file.sha256,
                }),
            };
            self.drive.upload(&upload, &mut self.sessions).await?.id
        };
        let stem = LocalStamp {
            bytes: file.bytes,
            sha256: file.sha256.clone(),
        };
        self.flac_stamps.record(&file.relative_path, &stem, &flac)?;
        let drive_form = DriveForm::Flac {
            bytes: flac.bytes,
            sha256: flac.sha256,
        };
        Ok(Some(archived(file, drive_file_id, drive_form)))
    }
}

fn archived(file: &MediaFile, drive_file_id: DriveFileId, drive_form: DriveForm) -> ArchivedFile {
    ArchivedFile {
        relative_path: file.relative_path.clone(),
        drive_file_id,
        bytes: file.bytes,
        sha256: file.sha256.clone(),
        drive_form,
    }
}

/// An empty receipt would read as a verified archive and let the purge delete the folder, so a
/// manifest with no call video and no mixed audio is refused everywhere a receipt is made or
/// checked.
pub(crate) fn require_call_media(manifest: &MediaManifest) -> Result<(), ArchiveError> {
    if manifest.files.iter().any(|file| is_call_media(file.role)) {
        Ok(())
    } else {
        Err(ArchiveError::NoCallMedia)
    }
}

fn is_call_media(role: MediaRole) -> bool {
    match role {
        MediaRole::CallVideo | MediaRole::MixedAudio => true,
        MediaRole::LocalStem
        | MediaRole::RemoteStem
        | MediaRole::FinalizeRecord
        | MediaRole::VideoFragment
        | MediaRole::AudioManifest
        | MediaRole::VideoManifest => false,
    }
}

pub(crate) fn local_path(folder: &Path, relative_path: &MediaPath) -> PathBuf {
    let (folder_names, name) = relative_path.parts();
    folder_names
        .iter()
        .fold(folder.to_owned(), |path, part| path.join(part))
        .join(name)
}
