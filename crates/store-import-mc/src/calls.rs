//! Call folders: the STT reply cache and the media index. Files stay where they are; these rows
//! say where each one is.

use lifefs_import_mc::records::{
    CallArchive, MediaIndexRecord, MediaPlacement, MediaRole, StemSide, SttArtifact, SttCacheRecord,
};
use sqlx::PgConnection;
use time::OffsetDateTime;

use super::stored_size;
use lifefs_store::Result;
use lifefs_store::import::to_db;

pub(super) async fn write_stt_replies(
    connection: &mut PgConnection,
    records: &[&SttCacheRecord],
) -> Result<()> {
    if records.is_empty() {
        return Ok(());
    }
    let (artifacts, window_indexes, sides) = artifact_columns(records);
    let folders: Vec<&str> = records
        .iter()
        .map(|record| record.call_folder.as_str())
        .collect();
    let file_names: Vec<&str> = records
        .iter()
        .map(|record| record.file_name.as_str())
        .collect();
    let keys: Vec<_> = records
        .iter()
        .map(|record| record.cache_key.as_ref())
        .collect();
    let request_keys: Vec<Option<&str>> = keys
        .iter()
        .map(|key| key.map(|key| key.request_key.as_str()))
        .collect();
    let samples: Vec<Option<Vec<u8>>> = keys
        .iter()
        .map(|key| {
            key.and_then(|key| key.samples_sha256)
                .map(|digest| digest.as_bytes().to_vec())
        })
        .collect();
    let audio: Vec<Option<Vec<u8>>> = keys
        .iter()
        .map(|key| key.map(|key| key.audio_sha256.as_bytes().to_vec()))
        .collect();
    let raws: Vec<&str> = records.iter().map(|record| record.raw.as_str()).collect();
    let digests: Vec<Vec<u8>> = records
        .iter()
        .map(|record| record.content_sha256.as_bytes().to_vec())
        .collect();
    sqlx::query!(
        "INSERT INTO stt_replies (call_folder, file_name, artifact, window_index, side,
                                  request_key, samples_sha256, audio_sha256, raw, content_sha256)
         SELECT * FROM UNNEST($1::text[], $2::text[], $3::text[], $4::int[], $5::text[],
                              $6::text[], $7::bytea[], $8::bytea[], $9::text[], $10::bytea[])",
        &folders as &[&str],
        &file_names as &[&str],
        &artifacts as &[&str],
        &window_indexes as &[Option<i32>],
        &sides as &[Option<&str>],
        &request_keys as &[Option<&str>],
        &samples as &[Option<Vec<u8>>],
        &audio as &[Option<Vec<u8>>],
        &raws as &[&str],
        &digests,
    )
    .execute(connection)
    .await?;
    Ok(())
}

type ArtifactColumns = (
    Vec<&'static str>,
    Vec<Option<i32>>,
    Vec<Option<&'static str>>,
);

/// The artifact, window index and side columns of each reply.
fn artifact_columns(records: &[&SttCacheRecord]) -> ArtifactColumns {
    let mut artifacts = Vec::with_capacity(records.len());
    let mut window_indexes = Vec::with_capacity(records.len());
    let mut sides = Vec::with_capacity(records.len());
    for record in records {
        let (artifact, window_index, side) = match record.artifact {
            SttArtifact::WindowReply { window, side } => {
                ("window_reply", Some(i32::from(window)), Some(side))
            }
            SttArtifact::ClipReply { side } => ("clip_reply", None, Some(side)),
            SttArtifact::Choice => ("choice", None, None),
            SttArtifact::Coherence => ("coherence", None, None),
        };
        artifacts.push(artifact);
        window_indexes.push(window_index);
        sides.push(side.map(|side| match side {
            StemSide::Mic => "mic",
            StemSide::Remote => "remote",
        }));
    }
    (artifacts, window_indexes, sides)
}

/// The `media_files` columns, one vector per column.
#[derive(Default)]
struct FileColumns<'a> {
    folders: Vec<&'a str>,
    paths: Vec<&'a str>,
    roles: Vec<&'static str>,
    placements: Vec<&'static str>,
    local_sizes: Vec<Option<i64>>,
    accounts: Vec<Option<&'a str>>,
    file_ids: Vec<Option<&'a str>>,
    drive_names: Vec<Option<&'a str>>,
    drive_sizes: Vec<Option<i64>>,
    md5s: Vec<Option<&'a str>>,
    links: Vec<Option<&'a str>>,
}

fn file_columns<'a>(records: &[&'a MediaIndexRecord]) -> Result<FileColumns<'a>> {
    let mut columns = FileColumns::default();
    for (record, file) in records
        .iter()
        .flat_map(|record| record.files.iter().map(move |file| (record, file)))
    {
        let (placement, local_size, copy) = match &file.placement {
            MediaPlacement::Local { size_bytes } => ("local", Some(*size_bytes), None),
            MediaPlacement::Drive { copy } => ("drive", None, Some(copy)),
            MediaPlacement::LocalAndDrive { size_bytes, copy } => {
                ("local_and_drive", Some(*size_bytes), Some(copy))
            }
            MediaPlacement::InVideoMix => ("in_video_mix", None, None),
        };
        columns.folders.push(&record.call_folder);
        columns.paths.push(&file.relative_path);
        columns.roles.push(role_name(file.role));
        columns.placements.push(placement);
        columns.local_sizes.push(
            local_size
                .map(|size| stored_size(size, "local_size_bytes"))
                .transpose()?,
        );
        columns
            .accounts
            .push(copy.map(|copy| copy.account.as_str()));
        columns
            .file_ids
            .push(copy.map(|copy| copy.file_id.as_str()));
        columns
            .drive_names
            .push(copy.map(|copy| copy.drive_name.as_str()));
        columns.drive_sizes.push(
            copy.map(|copy| stored_size(copy.size_bytes, "drive_size_bytes"))
                .transpose()?,
        );
        columns.md5s.push(copy.map(|copy| copy.md5.as_str()));
        columns
            .links
            .push(copy.and_then(|copy| copy.web_view_link.as_deref()));
    }
    Ok(columns)
}

pub(super) async fn write_media_indexes(
    connection: &mut PgConnection,
    records: &[&MediaIndexRecord],
) -> Result<()> {
    if records.is_empty() {
        return Ok(());
    }
    let folders: Vec<&str> = records
        .iter()
        .map(|record| record.call_folder.as_str())
        .collect();
    let mut archives = Vec::with_capacity(records.len());
    let mut deleted_at = Vec::with_capacity(records.len());
    for record in records {
        let (archive, deleted) = match &record.archive {
            CallArchive::LocalOnly => ("local_only", None),
            CallArchive::Uploading => ("uploading", None),
            CallArchive::Uploaded => ("uploaded", None),
            CallArchive::MediaDeleted { deleted_at } => (
                "media_deleted",
                Some(to_db(*deleted_at, "media_deleted_at")?),
            ),
        };
        archives.push(archive);
        deleted_at.push(deleted);
    }
    sqlx::query!(
        "INSERT INTO call_archives (call_folder, archive, media_deleted_at)
         SELECT * FROM UNNEST($1::text[], $2::text[], $3::timestamptz[])",
        &folders as &[&str],
        &archives as &[&str],
        &deleted_at as &[Option<OffsetDateTime>],
    )
    .execute(&mut *connection)
    .await?;
    insert_media_files(connection, &file_columns(records)?).await
}

async fn insert_media_files(
    connection: &mut PgConnection,
    columns: &FileColumns<'_>,
) -> Result<()> {
    sqlx::query!(
        "INSERT INTO media_files (call_folder, relative_path, role, placement, local_size_bytes,
                                  drive_account, drive_file_id, drive_name, drive_size_bytes,
                                  drive_md5, drive_web_view_link, drive_file_id_form)
         SELECT f.*, CASE WHEN f.file_id IS NOT NULL THEN 'drive_id' END
         FROM UNNEST($1::text[], $2::text[], $3::text[], $4::text[], $5::bigint[],
                     $6::text[], $7::text[], $8::text[], $9::bigint[], $10::text[],
                     $11::text[])
           AS f(call_folder, relative_path, role, placement, local_size_bytes, account,
                file_id, drive_name, drive_size_bytes, md5, link)",
        &columns.folders as &[&str],
        &columns.paths as &[&str],
        &columns.roles as &[&str],
        &columns.placements as &[&str],
        &columns.local_sizes as &[Option<i64>],
        &columns.accounts as &[Option<&str>],
        &columns.file_ids as &[Option<&str>],
        &columns.drive_names as &[Option<&str>],
        &columns.drive_sizes as &[Option<i64>],
        &columns.md5s as &[Option<&str>],
        &columns.links as &[Option<&str>],
    )
    .execute(connection)
    .await?;
    Ok(())
}

const fn role_name(role: MediaRole) -> &'static str {
    match role {
        MediaRole::MicStem => "mic_stem",
        MediaRole::RemoteStem => "remote_stem",
        MediaRole::CallVideo => "call_video",
        MediaRole::VideoFragment => "video_fragment",
        MediaRole::VideoInit => "video_init",
        MediaRole::VideoPlaylist => "video_playlist",
        MediaRole::AudioManifest => "audio_manifest",
        MediaRole::VideoManifest => "video_manifest",
        MediaRole::FinalizeRecord => "finalize_record",
        MediaRole::DriveRecord => "drive_record",
        MediaRole::FirstSeenRecord => "first_seen_record",
    }
}
