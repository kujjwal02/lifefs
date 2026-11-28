//! The note's Recording section (decision 115): `lifefs://call/...` links to the call's files,
//! which the app opens on the file on the Mac or on the Drive stream (decision 107), and the
//! Drive folder once the call is archived. Where each file is comes from the media record, as the
//! meeting page reads it (decision 70); lifefs keeps no Drive id per file. The store renders the
//! note again when an archive, purge or restore line moves the record.

use std::collections::BTreeMap;

use jiff::Timestamp;
use jiff::tz::TimeZone;
use lifefs_core::{DriveFileId, MediaLink, MediaManifest, MediaRole, MediaTarget, MeetingId, Stem};
use lifefs_projector::{RecordingLinks, RecordingPart, VideoLink};
use lifefs_store::call_audio::call_of_meeting;
use lifefs_store::call_media::{CallMediaRecord, FinalizedFiles, LocalFiles};
use lifefs_store::{ImportedFileKind, ImportedPlace, ImportedRecording, Store};

use crate::fault::StepFault;

const BYTES_PER_MB: u64 = 1_000_000;
const MS_PER_MINUTE: u64 = 60_000;

/// The meeting's recording links. `None` when it has no recording to link: no media record or
/// imported file, no call folder name, or media that the meeting purge erased.
pub(crate) async fn links(
    store: &Store,
    meeting: MeetingId,
    time_zone: &TimeZone,
) -> Result<Option<RecordingLinks>, StepFault> {
    let call = call_of_meeting(store, meeting)
        .await
        .map_err(|error| StepFault::store(&error))?;
    if let Some(call) = call {
        let record = store
            .call_media(call)
            .await
            .map_err(|error| StepFault::store(&error))?;
        return record
            .map(|record| captured(&record, time_zone))
            .transpose()
            .map(Option::flatten);
    }
    let Some(recording) = store
        .imported_recording(meeting)
        .await
        .map_err(|error| StepFault::store(&error))?
    else {
        return Ok(None);
    };
    let folder = store
        .meeting_detail(meeting)
        .await
        .map_err(|error| StepFault::store(&error))?
        .and_then(|detail| detail.summary.call_folder);
    folder
        .map(|folder| imported(&recording, &folder))
        .transpose()
}

/// Where a captured call's files are, from the record's local files.
#[derive(Clone, Copy)]
enum FilesPlace {
    OnMac,
    /// The purge deleted every file; Drive holds them when the call was archived.
    OffMac,
    /// The video purge (decision 112) deleted the video; the stems stay.
    VideoDeleted {
        deleted_at: Timestamp,
    },
}

fn captured(
    record: &CallMediaRecord,
    time_zone: &TimeZone,
) -> Result<Option<RecordingLinks>, StepFault> {
    let Some(folder) = record.call_folder.as_ref() else {
        return Ok(None);
    };
    let place = match record.local_files {
        LocalFiles::OnDisk | LocalFiles::DeleteDue { .. } | LocalFiles::Kept { .. } => {
            FilesPlace::OnMac
        }
        LocalFiles::Deleted { .. } => FilesPlace::OffMac,
        LocalFiles::VideoDeleted { deleted_at } => FilesPlace::VideoDeleted { deleted_at },
        // The meeting was purged, so it has no note to render.
        LocalFiles::EraseDue { .. } | LocalFiles::Erased { .. } => return Ok(None),
    };
    let folder_name = folder.as_str();
    let drive_folder_url = record.drive_folder_id.as_ref().map(drive_folder_url);
    let is_on_drive = match place {
        FilesPlace::OnMac | FilesPlace::VideoDeleted { .. } => false,
        FilesPlace::OffMac => drive_folder_url.is_some(),
    };
    let (video, parts) = match &record.files {
        FinalizedFiles::Failed => (None, Vec::new()),
        FinalizedFiles::Written { manifest, .. } => (
            captured_video(manifest, folder_name, place, is_on_drive)?,
            parts(folder_name, &captured_stems(manifest), is_on_drive)?,
        ),
    };
    let video_purged_on = match place {
        FilesPlace::VideoDeleted { deleted_at } => Some(
            deleted_at
                .to_zoned(time_zone.clone())
                .strftime("%Y-%m-%d")
                .to_string(),
        ),
        FilesPlace::OnMac | FilesPlace::OffMac => None,
    };
    Ok(Some(RecordingLinks {
        video,
        video_purged_on,
        parts,
        folder_url: link(folder_name, MediaTarget::Folder)?,
        drive_folder_url,
    }))
}

fn captured_video(
    manifest: &MediaManifest,
    folder_name: &str,
    place: FilesPlace,
    is_on_drive: bool,
) -> Result<Option<VideoLink>, StepFault> {
    let Some(file) = manifest
        .files
        .iter()
        .find(|file| file.role == MediaRole::CallVideo)
    else {
        return Ok(None);
    };
    match place {
        FilesPlace::VideoDeleted { .. } => Ok(None),
        FilesPlace::OnMac | FilesPlace::OffMac => Ok(Some(VideoLink {
            url: link(folder_name, MediaTarget::Video)?,
            length_label: Some(format!(
                "{} min, {} MB",
                manifest.duration_ms.div_ceil(MS_PER_MINUTE),
                file.bytes.div_ceil(BYTES_PER_MB)
            )),
            is_on_drive,
        })),
    }
}

/// Each segment's stems, by segment number.
fn captured_stems(manifest: &MediaManifest) -> BTreeMap<u32, Vec<Stem>> {
    let mut segments: BTreeMap<u32, Vec<Stem>> = BTreeMap::new();
    for file in &manifest.files {
        let stem = match file.role {
            MediaRole::LocalStem => Stem::Local,
            MediaRole::RemoteStem => Stem::Remote,
            MediaRole::CallVideo
            | MediaRole::MixedAudio
            | MediaRole::FinalizeRecord
            | MediaRole::VideoFragment
            | MediaRole::AudioManifest
            | MediaRole::VideoManifest => continue,
        };
        if let Some(segment) = file.segment() {
            segments.entry(segment).or_default().push(stem);
        }
    }
    segments
}

fn imported(recording: &ImportedRecording, folder: &str) -> Result<RecordingLinks, StepFault> {
    let mut video = None;
    let mut segments: BTreeMap<u32, (Vec<Stem>, bool)> = BTreeMap::new();
    for file in &recording.files {
        let is_on_drive = match file.place {
            ImportedPlace::Drive(_) => true,
            ImportedPlace::Mac | ImportedPlace::MacAndDrive(_) => false,
        };
        let (segment, stem) = match file.kind {
            ImportedFileKind::CallVideo => {
                video = Some(VideoLink {
                    url: link(folder, MediaTarget::Video)?,
                    length_label: None,
                    is_on_drive,
                });
                continue;
            }
            ImportedFileKind::LocalStem { segment } => (segment, Stem::Local),
            ImportedFileKind::RemoteStem { segment } => (segment, Stem::Remote),
        };
        let (stems, is_part_on_drive) = segments.entry(segment).or_insert((Vec::new(), true));
        stems.push(stem);
        *is_part_on_drive &= is_on_drive;
    }
    let mut parts = Vec::with_capacity(segments.len());
    let is_split = segments.len() > 1;
    for (segment, (stems, is_on_drive)) in &segments {
        parts.push(part(folder, *segment, stems, is_split, *is_on_drive)?);
    }
    Ok(RecordingLinks {
        video,
        video_purged_on: None,
        parts,
        folder_url: link(folder, MediaTarget::Folder)?,
        // The import keeps Drive ids per file, not the call's Drive folder.
        drive_folder_url: None,
    })
}

fn parts(
    folder: &str,
    segments: &BTreeMap<u32, Vec<Stem>>,
    is_on_drive: bool,
) -> Result<Vec<RecordingPart>, StepFault> {
    let is_split = segments.len() > 1;
    segments
        .iter()
        .map(|(segment, stems)| part(folder, *segment, stems, is_split, is_on_drive))
        .collect()
}

fn part(
    folder: &str,
    segment: u32,
    stems: &[Stem],
    is_split: bool,
    is_on_drive: bool,
) -> Result<RecordingPart, StepFault> {
    let stem_url = |wanted: Stem| -> Result<Option<String>, StepFault> {
        stems
            .contains(&wanted)
            .then(|| {
                link(
                    folder,
                    MediaTarget::Stem {
                        number: segment,
                        stem: wanted,
                    },
                )
            })
            .transpose()
    };
    Ok(RecordingPart {
        label: is_split.then(|| format!("Part {segment}")),
        mic_url: stem_url(Stem::Local)?,
        remote_url: stem_url(Stem::Remote)?,
        is_on_drive,
    })
}

// The store reads each folder name through the same rule, so a refusal here is a code fault.
fn link(folder: &str, target: MediaTarget) -> Result<String, StepFault> {
    MediaLink::new(folder, target)
        .map(|link| link.to_string())
        .map_err(|error| StepFault::needs_code_fix(format!("recording link: {error}")))
}

fn drive_folder_url(folder: &DriveFileId) -> String {
    format!("https://drive.google.com/drive/folders/{folder}")
}
