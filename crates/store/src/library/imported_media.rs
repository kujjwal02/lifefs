//! The recording of a meeting imported from meeting-capture, read from the import's media index
//! (`call_archives` and `media_files`, cutover section 3). The index names each file by its call
//! folder and its path inside it. `scripts/clone-mc-calls.sh` clones mc's call folders into the
//! app's own calls folder under the same names, so a file the index places on the Mac plays from
//! there, and lifefs never reads mc's data folder. The index is frozen at import: nothing moves an
//! imported recording, so it has a fixed place and no lifecycle.

use std::collections::BTreeMap;

use lifefs_core::{DriveFileId, MediaPath, MeetingId, stem_segment_of};
use sqlx::PgConnection;
use uuid::Uuid;

use super::{MeetingMedia, MeetingSummary};
use crate::{Error, Result, Store};

/// Where an imported meeting's recording is. A meeting whose index lists no playable file has
/// no recording, so it has no value of this type.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImportedMedia {
    /// mc kept at least one playable file on the Mac.
    OnMac,
    /// mc's purge deleted the files from the Mac after the Drive upload. Only Drive has them.
    OnDrive,
}

impl ImportedMedia {
    /// The wire name of the meeting's media state.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::OnMac => "imported_on_mac",
            Self::OnDrive => "imported_on_drive",
        }
    }
}

/// The Drive copy of one imported file: its id, which the server streams, and the link that
/// opens it in a browser.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportedDriveLink {
    pub file_id: DriveFileId,
    pub open_url: String,
}

impl ImportedDriveLink {
    /// mc's `drive.json` can omit the link Drive gave at upload, so the file id rebuilds it.
    fn of(file_id: DriveFileId, web_view_link: Option<&str>) -> Self {
        Self {
            open_url: web_view_link.map_or_else(
                || format!("https://drive.google.com/file/d/{file_id}/view"),
                str::to_owned,
            ),
            file_id,
        }
    }
}

/// The Drive copy of one imported file as mc recorded it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ImportedDriveCopy {
    Linked(ImportedDriveLink),
    /// mc recorded an id that is no Drive id. The copy is kept as mc wrote it, but nothing can
    /// stream it or open it in Drive.
    IdUnreadable,
}

/// Where one imported file is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ImportedPlace {
    Mac,
    Drive(ImportedDriveCopy),
    MacAndDrive(ImportedDriveCopy),
}

/// The `media_files.drive_file_id_form` values.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DriveFileIdForm {
    DriveId,
    Unreadable,
}

impl DriveFileIdForm {
    fn parse(stored: Option<&str>) -> Result<Self> {
        match stored {
            Some("drive_id") => Ok(Self::DriveId),
            Some("unreadable") => Ok(Self::Unreadable),
            Some(_) | None => Err(Error::Corrupt {
                field: "drive_file_id_form",
            }),
        }
    }
}

/// What one playable imported file holds. A stem's segment counts from 1.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImportedFileKind {
    CallVideo,
    LocalStem { segment: u32 },
    RemoteStem { segment: u32 },
}

/// One playable file of an imported meeting.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportedFile {
    pub kind: ImportedFileKind,
    pub relative_path: MediaPath,
    pub place: ImportedPlace,
}

/// The playable files of an imported meeting, in the meeting's call folder. Where the recording
/// is as a whole is the meeting's [`MeetingMedia::Imported`], which [`add_imported_media`] alone
/// decides.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportedRecording {
    pub files: Vec<ImportedFile>,
}

/// The `media_files` roles the player can play. mc's names for the stems differ from core's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PlayableRole {
    CallVideo,
    MicStem,
    RemoteStem,
}

impl PlayableRole {
    const ALL: [Self; 3] = [Self::CallVideo, Self::MicStem, Self::RemoteStem];

    const fn as_str(self) -> &'static str {
        match self {
            Self::CallVideo => "call_video",
            Self::MicStem => "mic_stem",
            Self::RemoteStem => "remote_stem",
        }
    }

    fn parse(stored: &str) -> Result<Self> {
        Self::ALL
            .into_iter()
            .find(|role| role.as_str() == stored)
            .ok_or(Error::Corrupt { field: "role" })
    }
}

/// The `media_files` placements of a file the player can reach. A stem `in_video_mix` has no
/// file of its own: only the video's Drive copy holds it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ReachablePlacement {
    Local,
    Drive,
    LocalAndDrive,
}

impl ReachablePlacement {
    const ALL: [Self; 3] = [Self::Local, Self::Drive, Self::LocalAndDrive];

    const fn as_str(self) -> &'static str {
        match self {
            Self::Local => "local",
            Self::Drive => "drive",
            Self::LocalAndDrive => "local_and_drive",
        }
    }

    const fn is_on_mac(self) -> bool {
        match self {
            Self::Local | Self::LocalAndDrive => true,
            Self::Drive => false,
        }
    }

    fn parse(stored: &str) -> Result<Self> {
        Self::ALL
            .into_iter()
            .find(|placement| placement.as_str() == stored)
            .ok_or(Error::Corrupt { field: "placement" })
    }
}

fn playable_roles() -> Vec<&'static str> {
    PlayableRole::ALL.map(PlayableRole::as_str).to_vec()
}

fn reachable_placements() -> Vec<&'static str> {
    ReachablePlacement::ALL
        .map(ReachablePlacement::as_str)
        .to_vec()
}

fn placements_on_mac() -> Vec<&'static str> {
    ReachablePlacement::ALL
        .into_iter()
        .filter(|placement| placement.is_on_mac())
        .map(ReachablePlacement::as_str)
        .collect()
}

impl Store {
    /// The recording of an imported meeting, `None` when the meeting is unknown, deleted, not
    /// imported, or its index lists no playable file.
    ///
    /// # Errors
    /// [`crate::Error::Database`], or [`crate::Error::Corrupt`] for an index row the import's
    /// CHECK constraints should have refused.
    pub async fn imported_recording(
        &self,
        meeting: MeetingId,
    ) -> Result<Option<ImportedRecording>> {
        let rows = sqlx::query!(
            r#"SELECT f.relative_path, f.role, f.placement, f.drive_file_id, f.drive_web_view_link,
                      f.drive_file_id_form
               FROM meetings m
               JOIN legacy_mc_meetings l ON l.meeting_id = m.id
               JOIN media_files f ON f.call_folder = m.stream_key
               WHERE m.id = $1 AND f.role = ANY($2) AND f.placement = ANY($3)
                 AND NOT EXISTS (SELECT 1 FROM meeting_deletions d WHERE d.meeting_id = m.id)
               ORDER BY f.relative_path"#,
            meeting.as_uuid(),
            &playable_roles() as &[&str],
            &reachable_placements() as &[&str],
        )
        .fetch_all(&self.pool)
        .await?;
        if rows.is_empty() {
            return Ok(None);
        }
        let files = rows
            .into_iter()
            .map(|row| {
                imported_file(
                    &row.role,
                    &row.relative_path,
                    &row.placement,
                    StoredDriveCopy {
                        file_id: row.drive_file_id.as_deref(),
                        web_view_link: row.drive_web_view_link.as_deref(),
                        form: row.drive_file_id_form.as_deref(),
                    },
                )
            })
            .collect::<Result<Vec<_>>>()?;
        Ok(Some(ImportedRecording { files }))
    }
}

/// The Drive columns of one `media_files` row.
#[derive(Clone, Copy)]
struct StoredDriveCopy<'a> {
    file_id: Option<&'a str>,
    web_view_link: Option<&'a str>,
    form: Option<&'a str>,
}

impl StoredDriveCopy<'_> {
    fn copy(self) -> Result<ImportedDriveCopy> {
        let corrupt = || Error::Corrupt {
            field: "drive_file_id",
        };
        match DriveFileIdForm::parse(self.form)? {
            DriveFileIdForm::DriveId => {
                let file_id = self
                    .file_id
                    .and_then(|file_id| DriveFileId::parse(file_id).ok())
                    .ok_or_else(corrupt)?;
                Ok(ImportedDriveCopy::Linked(ImportedDriveLink::of(
                    file_id,
                    self.web_view_link,
                )))
            }
            DriveFileIdForm::Unreadable => Ok(ImportedDriveCopy::IdUnreadable),
        }
    }
}

fn imported_file(
    role: &str,
    relative_path: &str,
    placement: &str,
    drive: StoredDriveCopy<'_>,
) -> Result<ImportedFile> {
    let relative_path = MediaPath::parse(relative_path).map_err(|_bad| Error::Corrupt {
        field: "relative_path",
    })?;
    let segment = || {
        stem_segment_of(relative_path.parts().1).ok_or(Error::Corrupt {
            field: "relative_path",
        })
    };
    let kind = match PlayableRole::parse(role)? {
        PlayableRole::CallVideo => ImportedFileKind::CallVideo,
        PlayableRole::MicStem => ImportedFileKind::LocalStem {
            segment: segment()?,
        },
        PlayableRole::RemoteStem => ImportedFileKind::RemoteStem {
            segment: segment()?,
        },
    };
    let place = match ReachablePlacement::parse(placement)? {
        ReachablePlacement::Local => ImportedPlace::Mac,
        ReachablePlacement::Drive => ImportedPlace::Drive(drive.copy()?),
        ReachablePlacement::LocalAndDrive => ImportedPlace::MacAndDrive(drive.copy()?),
    };
    Ok(ImportedFile {
        kind,
        relative_path,
        place,
    })
}

/// Sets the media state and call folder of each imported meeting on the page, in one query.
/// A captured meeting has a call, so the query skips it.
pub(super) async fn add_imported_media(
    connection: &mut PgConnection,
    meetings: &mut [MeetingSummary],
) -> Result<()> {
    let imported: Vec<Uuid> = meetings
        .iter()
        .filter(|meeting| meeting.call.is_none())
        .map(|meeting| meeting.id.as_uuid())
        .collect();
    if imported.is_empty() {
        return Ok(());
    }
    let rows = sqlx::query!(
        r#"SELECT m.id, f.call_folder, bool_or(f.placement = ANY($4)) AS "is_on_mac!"
           FROM meetings m
           JOIN legacy_mc_meetings l ON l.meeting_id = m.id
           JOIN media_files f ON f.call_folder = m.stream_key
           WHERE m.id = ANY($1) AND f.role = ANY($2) AND f.placement = ANY($3)
           GROUP BY m.id, f.call_folder"#,
        &imported,
        &playable_roles() as &[&str],
        &reachable_placements() as &[&str],
        &placements_on_mac() as &[&str],
    )
    .fetch_all(&mut *connection)
    .await?;
    let mut found: BTreeMap<Uuid, (ImportedMedia, String)> = rows
        .into_iter()
        .map(|row| {
            let media = if row.is_on_mac {
                ImportedMedia::OnMac
            } else {
                ImportedMedia::OnDrive
            };
            (row.id, (media, row.call_folder))
        })
        .collect();
    for meeting in meetings {
        if let Some((media, call_folder)) = found.remove(&meeting.id.as_uuid()) {
            meeting.media = MeetingMedia::Imported(media);
            meeting.call_folder = Some(call_folder);
        }
    }
    Ok(())
}
