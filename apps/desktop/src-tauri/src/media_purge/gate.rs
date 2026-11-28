//! The checks a purge passes beside the record's own: the job is done, Drive holds the archive
//! (a video purge has none to check, and no copy may have landed since its mark), and the job
//! is closed.

use std::path::Path;

use lifefs_core::PurgeKept;
use lifefs_desktop_jobs::{ArchiveCheck, DesktopJobQueue, refuse_landed_copy};
use lifefs_device_token::DeviceTokenFile;

use super::plan::PurgeDueRecord;
use super::scope::{Approved, PurgeScope};
use crate::server::ServerClient;

/// What a check needs beside the record: the Drive check, the job queue, and the runtime the
/// Drive check runs on from the purge's blocking thread. One gate serves one run, so the run
/// asks the server for one Drive grant.
pub(super) struct PurgeGate {
    pub(super) archive: ArchiveCheck,
    pub(super) queue: DesktopJobQueue,
    runtime: tokio::runtime::Handle,
}

/// What a matched folder still holds for the purge.
pub(super) enum FolderLeft {
    /// Media files the record's purge deletes.
    Media { approved: Approved },
    /// They went in an earlier run; what follows them and the line are left.
    RecordsOnly,
}

impl PurgeGate {
    /// Whether the folder's files may go: the job has finished, Drive holds the archive (when
    /// media is left), and the job is closed.
    /// Gives the reason the files stay when it does not open.
    pub(super) fn opens(
        &self,
        folder: &Path,
        record: &PurgeDueRecord,
        left: &FolderLeft,
        scope: PurgeScope,
    ) -> Result<(), Option<PurgeKept>> {
        let verify = || match left {
            FolderLeft::Media {
                approved: Approved::AllMedia { drive_folder_id },
            } => self.runtime.block_on(self.archive.verify(
                folder,
                &record.manifest,
                drive_folder_id,
                record.drive_account.as_ref(),
            )),
            // No Drive copy to check; the switch stood in for it. A copy that landed since the
            // mark hands the call to the purge of every file.
            FolderLeft::Media {
                approved: Approved::VideoOnly,
            } => refuse_landed_copy(folder),
            FolderLeft::RecordsOnly => Ok(()),
        };
        let gate = self
            .queue
            .refuse_unfinished_job(folder)
            .and_then(|()| verify())
            .and_then(|()| {
                self.queue
                    .close_for_purge(&record.call_key, folder, scope.leaves())
            });
        gate.map_err(|refusal| {
            crate::log::warn(
                refusal.kind(),
                "a call's media is not purged; its files stay",
            );
            refusal.kept_reason()
        })
    }
}

pub(super) fn purge_gate(server: &ServerClient, queue_file: &Path) -> Option<PurgeGate> {
    let Some(token_path) = server.token_path() else {
        crate::log::debug(
            "media_purge.no_token_path",
            "no token folder, so no media purge",
        );
        return None;
    };
    let archive = ArchiveCheck::new(
        server.base_url().as_str(),
        DeviceTokenFile::at(token_path.to_path_buf()),
    );
    let queue = DesktopJobQueue::open(queue_file);
    match (archive, queue) {
        (Ok(archive), Ok(queue)) => Some(PurgeGate {
            archive,
            queue,
            runtime: tokio::runtime::Handle::current(),
        }),
        (Err(error), _) | (_, Err(error)) => {
            crate::log::warn(error.kind(), "the media purge could not start its checks");
            None
        }
    }
}
