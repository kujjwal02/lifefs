//! The Google Drive archive of a finalized call folder: upload, verify, restore and erase, and a
//! ranged stream of one archived file for a player that seeks.
//! Adapted from mc `crates/pipeline/src/drive.rs` and `archive/mod.rs` (F24), on the async HTTP
//! client. Drive reports a SHA-256 for every file, so the check uses the manifest's checksum where
//! mc compared MD5. Also the purge record a purged call folder keeps.
//!
//! A WAV stem goes to Drive as lossless FLAC (`flac`, `flac_copy`); the local stem stays WAV.
//! Every other file goes up as it is. The receipt names the form of each Drive copy, and a
//! restore decodes a FLAC back into the WAV the manifest names.
//!
//! The client holds one short-lived access token from the server's `POST /google/drive/token`,
//! and asks its [`AccessTokenSource`] for a new one when Drive refuses it. No refresh token
//! reaches this crate. One archive, restore, erase or purge runs per call folder at a time
//! ([`ArchiveLock`]). This crate deletes local media in [`erase_call_media`] only. The retention
//! purge is a `CallMedia` step that the desktop owns; it holds the same lock.

mod archive;
mod checksum;
mod download;
mod drive;
mod drive_files;
mod drive_transfer;
mod erase;
mod error;
mod flac;
mod flac_copy;
mod flac_stamps;
mod lock;
mod purge_record;
mod receipt;
mod restore;
mod sessions;
mod stream;
mod upload;
mod verify;

pub use archive::archive_call;
pub use drive::{
    AccessTokenSource, ArchiveFolder, DriveClient, DriveReader, ReadOnly, TokenRenewal,
};
pub use drive_transfer::{DownloadedFile, UploadedFile};
pub use erase::{ArchivedCopy, EraseTarget, Erased, ErasedMedia, erase_call_media};
pub use error::{ArchiveError, ArchiveLogFields, DriveError};
pub use lock::ArchiveLock;
pub use purge_record::PurgeRecord;
pub use receipt::{ArchiveReceipt, ArchivedFile, DriveForm};
pub use restore::restore_call;
pub use stream::{DriveMedia, MediaExtent, RequestedRange};
pub use verify::{rebuild_receipt, verify_call};
