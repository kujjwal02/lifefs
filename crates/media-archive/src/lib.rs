//! The Google Drive archive of a finalized call folder: upload, verify file by file, restore.
//! Adapted from mc `crates/pipeline/src/drive.rs` and `archive/mod.rs` (F24), on the async HTTP
//! client. Drive reports a SHA-256 for every file, so the check uses the manifest's checksum where
//! mc compared MD5.
//!
//! This crate never deletes or replaces a local media file. The purge is a `CallMedia` step that
//! another module owns.

mod archive;
mod checksum;
mod drive;
mod error;
mod receipt;
mod restore;
mod transfer;

pub use archive::archive_call;
pub use drive::{DRIVE_FILE_SCOPE, DriveClient};
pub use error::{ArchiveError, DriveError};
pub use receipt::{ArchiveReceipt, ArchivedFile};
pub use restore::restore_call;
