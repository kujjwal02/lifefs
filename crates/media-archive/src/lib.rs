//! The Google Drive archive of a finalized call folder: upload, verify, restore and erase.
//! Adapted from mc `crates/pipeline/src/drive.rs` and `archive/mod.rs` (F24), on the async HTTP
//! client. Drive reports a SHA-256 for every file, so the check uses the manifest's checksum where
//! mc compared MD5. Also what a call folder holds for a person to open, and its purge record.
//!
//! The client holds one short-lived access token from the server's `POST /google/drive/token`;
//! no refresh token reaches this crate. One archive, restore or erase runs per call folder at a
//! time (`archive.lock`). This crate deletes local media in [`erase_call_media`] only. The
//! retention purge is a `CallMedia` step that the desktop owns.

mod archive;
mod checksum;
mod download;
mod drive;
mod drive_files;
mod erase;
mod error;
mod folder_media;
mod lock;
mod receipt;
mod restore;
mod sessions;
mod upload;
mod verify;

pub use archive::archive_call;
pub use drive::{DRIVE_FILE_SCOPE, DriveClient};
pub use erase::{ArchivedCopy, EraseTarget, Erased, ErasedMedia, erase_call_media};
pub use error::{ArchiveError, ArchiveLogFields, DriveError};
pub use folder_media::{
    CallFolderMedia, FolderVideo, PURGE_RECORD_FILE_NAME, PURGE_RECORD_SCHEMA_VERSION, PurgeRecord,
    StemSegment, stem_of,
};
pub use receipt::{ArchiveReceipt, ArchivedFile};
pub use restore::restore_call;
pub use verify::{rebuild_receipt, verify_call};
