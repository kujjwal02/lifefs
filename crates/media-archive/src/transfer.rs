//! File bytes to and from Drive: the resumable upload session and the checksummed download. From
//! mc `drive.rs` (`upload`:455, `put_session`:618, `download`:726).

use std::io::SeekFrom;
use std::path::Path;
use std::time::Duration;

use reqwest::StatusCode;
use reqwest::header::{CONTENT_RANGE, LOCATION, RANGE};
use tokio::io::{AsyncReadExt as _, AsyncSeekExt as _, AsyncWriteExt as _};

use crate::drive::{
    DriveClient, FILE_FIELDS, METADATA_TIMEOUT, RemoteFile, UPLOAD_URL, accepted, file_url,
    network_error, read_file,
};
use crate::error::{ArchiveError, DriveError};

/// Drive takes chunks in multiples of 256 KiB; 8 MiB keeps one chunk in memory.
const CHUNK_BYTES: u64 = 32 * 256 * 1024;
const TRANSFER_BASE_TIMEOUT: Duration = Duration::from_secs(60);
/// A slower link than this fails the chunk, so a stalled transfer cannot hang the job.
const MIN_TRANSFER_BYTES_PER_SEC: u64 = 64 * 1024;
/// Drive may report a lower range once after a fault. More chunks than this with no new byte held
/// means the session is stuck, and the job must end.
const MAX_CHUNKS_WITHOUT_PROGRESS: u32 = 3;

impl DriveClient {
    /// Uploads `local_path` into the Drive folder `parent` as `name` and returns what Drive
    /// reports for the finished file. The local file is only read.
    pub(crate) async fn upload(
        &self,
        local_path: &Path,
        name: &str,
        parent: &str,
        total_bytes: u64,
    ) -> Result<RemoteFile, ArchiveError> {
        let session_uri = self.start_session(name, parent, total_bytes).await?;
        let mut file = tokio::fs::File::open(local_path)
            .await
            .map_err(ArchiveError::local_file(local_path))?;
        let mut offset: u64 = 0;
        let mut progress = UploadProgress::default();
        loop {
            let chunk_bytes = CHUNK_BYTES.min(total_bytes - offset);
            let mut chunk = vec![0; usize::try_from(chunk_bytes).unwrap_or(usize::MAX)];
            file.seek(SeekFrom::Start(offset))
                .await
                .map_err(ArchiveError::local_file(local_path))?;
            file.read_exact(&mut chunk)
                .await
                .map_err(ArchiveError::local_file(local_path))?;
            // The session URI is the credential; no bearer token goes with it.
            let request = self
                .http
                .put(&session_uri)
                .timeout(transfer_timeout(chunk_bytes));
            let request = if total_bytes == 0 {
                request
            } else {
                let last_byte = offset + chunk_bytes - 1;
                request.header(
                    CONTENT_RANGE,
                    format!("bytes {offset}-{last_byte}/{total_bytes}"),
                )
            };
            let response = request.body(chunk).send().await.map_err(network_error)?;
            let response = accepted(response, "the upload session").await?;
            if response.status() != StatusCode::PERMANENT_REDIRECT {
                return Ok(read_file(response).await?);
            }
            offset = next_offset(&response)?;
            progress.record(offset)?;
            if offset >= total_bytes {
                return Err(DriveError::Other {
                    message: "Drive holds every byte but did not finish the upload".to_owned(),
                }
                .into());
            }
        }
    }

    async fn start_session(
        &self,
        name: &str,
        parent: &str,
        total_bytes: u64,
    ) -> Result<String, DriveError> {
        let metadata = serde_json::json!({ "name": name, "parents": [parent] });
        let media_type = media_type_for(name);
        let response = self
            .call("the call folder", |http| {
                http.post(UPLOAD_URL)
                    // Drive applies `fields` to the reply of the last chunk.
                    .query(&[("uploadType", "resumable"), ("fields", FILE_FIELDS)])
                    .header("X-Upload-Content-Type", media_type)
                    .header("X-Upload-Content-Length", total_bytes)
                    .timeout(METADATA_TIMEOUT)
                    .json(&metadata)
            })
            .await?;
        response
            .headers()
            .get(LOCATION)
            .and_then(|location| location.to_str().ok())
            .map(str::to_owned)
            .ok_or_else(|| DriveError::Other {
                message: "Drive started an upload but sent no session URI".to_owned(),
            })
    }

    /// Streams Drive file `id` into `staged_path`, a file the caller created. The caller hashes
    /// the file on disk and gives it its final name.
    pub(crate) async fn download(
        &self,
        id: &str,
        staged_path: &Path,
        expected_bytes: u64,
    ) -> Result<(), ArchiveError> {
        let url = file_url(id);
        let timeout = transfer_timeout(expected_bytes);
        let mut response = self
            .call("the file", |http| {
                http.get(&url).query(&[("alt", "media")]).timeout(timeout)
            })
            .await?;
        // No `create`: the caller made the file with `create_new`, so no other file is truncated.
        let mut staged = tokio::fs::OpenOptions::new()
            .write(true)
            .open(staged_path)
            .await
            .map_err(ArchiveError::local_file(staged_path))?;
        while let Some(block) = response.chunk().await.map_err(network_error)? {
            staged
                .write_all(&block)
                .await
                .map_err(ArchiveError::local_file(staged_path))?;
        }
        staged
            .sync_all()
            .await
            .map_err(ArchiveError::local_file(staged_path))
    }
}

/// How far one upload session has come, to end a session that Drive does not advance.
#[derive(Default)]
struct UploadProgress {
    highest_offset: u64,
    chunks_without_progress: u32,
}

impl UploadProgress {
    /// Progress is a new highest byte, so a range that moves back and forth still ends.
    fn record(&mut self, offset: u64) -> Result<(), DriveError> {
        if offset > self.highest_offset {
            self.highest_offset = offset;
            self.chunks_without_progress = 0;
            return Ok(());
        }
        self.chunks_without_progress += 1;
        if self.chunks_without_progress < MAX_CHUNKS_WITHOUT_PROGRESS {
            return Ok(());
        }
        // Retryable: a new session starts from byte 0 on the next run.
        Err(DriveError::Network {
            message: "the upload range at Drive did not advance".to_owned(),
        })
    }
}

/// `Range: bytes=0-<last>` names the bytes Drive holds; no header means none.
fn next_offset(response: &reqwest::Response) -> Result<u64, DriveError> {
    match response.headers().get(RANGE) {
        None => Ok(0),
        Some(range) => range
            .to_str()
            .ok()
            .and_then(|range| range.strip_prefix("bytes=0-"))
            .and_then(|last_byte| last_byte.parse::<u64>().ok())
            .map(|last_byte| last_byte + 1)
            .ok_or_else(|| DriveError::Other {
                message: "Drive sent an unreadable upload range".to_owned(),
            }),
    }
}

fn transfer_timeout(bytes: u64) -> Duration {
    TRANSFER_BASE_TIMEOUT + Duration::from_secs(bytes / MIN_TRANSFER_BYTES_PER_SEC)
}

fn media_type_for(name: &str) -> &'static str {
    let extension = Path::new(name)
        .extension()
        .map(|extension| extension.to_string_lossy().to_ascii_lowercase());
    match extension.as_deref() {
        Some("mp4") => "video/mp4",
        Some("flac") => "audio/flac",
        Some("m4a") => "audio/mp4",
        Some("wav") => "audio/wav",
        Some("ogg" | "opus") => "audio/ogg",
        Some("json") => "application/json",
        Some(_) | None => "application/octet-stream",
    }
}
