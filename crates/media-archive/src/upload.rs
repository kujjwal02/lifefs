//! The resumable upload of one file, from mc `drive.rs` (`upload`:455, `put_session`:618). The
//! file is hashed while it is sent, so it is read once, and a change after finalize shows as a
//! local mismatch. A session outlives a killed run through the [`SessionBook`], so the next run
//! goes on from the bytes Drive holds.

use std::io::SeekFrom;
use std::path::Path;
use std::time::Duration;

use backon::BackoffBuilder as _;
use lifefs_core::MediaRole;
use reqwest::StatusCode;
use reqwest::header::{CONTENT_RANGE, LOCATION, RANGE};
use sha2::{Digest as _, Sha256};
use tokio::io::{AsyncReadExt as _, AsyncSeekExt as _};

use crate::checksum::hex;
use crate::drive::{DriveClient, METADATA_TIMEOUT, is_transient, log_retry, refusal, retry_policy};
use crate::drive_files::{FILE_FIELDS, RemoteFile, read_file};
use crate::error::{ArchiveError, DriveError};
use crate::sessions::{SavedSession, SessionBook, SessionUri};

const UPLOAD_URL: &str = "https://www.googleapis.com/upload/drive/v3/files";
/// Drive takes chunks in multiples of 256 KiB; 8 MiB keeps one chunk in memory.
const CHUNK_BYTES: u64 = 32 * 256 * 1024;
const TRANSFER_BASE_TIMEOUT: Duration = Duration::from_secs(60);
/// A slower link than this fails the chunk, so a stalled send cannot hang the job.
const MIN_TRANSFER_BYTES_PER_SEC: u64 = 64 * 1024;
/// Drive may report a lower range once after a fault. More chunks than this with no new byte held
/// means the session is stuck, and the job must end.
const MAX_CHUNKS_WITHOUT_PROGRESS: u32 = 3;

/// One manifest file to send.
pub(crate) struct UploadFile<'a> {
    pub local_path: &'a Path,
    /// The path inside the call folder: the key of its saved session.
    pub relative_path: &'a str,
    pub name: &'a str,
    pub parent: &'a str,
    pub role: MediaRole,
    pub bytes: u64,
    /// Lowercase hex, from the manifest.
    pub sha256: &'a str,
}

/// What Drive said to one request on a session.
enum SessionReply {
    Finished(RemoteFile),
    /// Drive holds the bytes before this offset.
    Holds(u64),
    /// Drive dropped the session (404 or 410); a new one starts from byte 0.
    Gone,
}

/// The local file, read in order and hashed once per byte.
struct LocalSource {
    file: tokio::fs::File,
    hasher: Sha256,
    hashed_bytes: u64,
}

impl DriveClient {
    /// Uploads `upload` into its Drive folder and returns what Drive reports for the finished
    /// file. The local file is only read. A finished file whose bytes differ from the manifest
    /// is deleted at Drive again and the run fails with [`ArchiveError::LocalMismatch`].
    pub(crate) async fn upload(
        &self,
        upload: &UploadFile<'_>,
        sessions: &mut SessionBook,
    ) -> Result<RemoteFile, ArchiveError> {
        let on_disk = tokio::fs::metadata(upload.local_path)
            .await
            .map_err(ArchiveError::local_file(upload.local_path))?;
        if on_disk.len() != upload.bytes {
            return Err(local_mismatch(upload, "size"));
        }
        let mut source = LocalSource::open(upload.local_path).await?;
        let stored = self.send_file(upload, sessions, &mut source).await?;
        sessions.finish(upload.relative_path)?;
        if source.sha256() != upload.sha256 {
            // The bytes sent are not the manifest's file; a copy of them is no archive.
            self.delete(&stored.id).await?;
            return Err(local_mismatch(upload, "SHA-256"));
        }
        Ok(stored)
    }

    async fn send_file(
        &self,
        upload: &UploadFile<'_>,
        sessions: &mut SessionBook,
        source: &mut LocalSource,
    ) -> Result<RemoteFile, ArchiveError> {
        let (mut session, mut offset) = self.resume_or_start(upload, sessions).await?;
        let mut progress = UploadProgress::default();
        let mut backoff = retry_policy().build();
        loop {
            let reply = match self.send_chunk(&session, source, upload, offset).await {
                Ok(reply) => reply,
                Err(ArchiveError::Drive(error)) if is_transient(&error) => {
                    let Some(wait) = backoff.next() else {
                        return Err(error.into());
                    };
                    log_retry(&error, wait);
                    tokio::time::sleep(wait).await;
                    self.session_status(&session, upload.bytes).await?
                }
                Err(error) => return Err(error),
            };
            match reply {
                SessionReply::Finished(stored) => return Ok(stored),
                SessionReply::Holds(held) => {
                    offset = held;
                    if progress.record(offset)? {
                        backoff = retry_policy().build();
                    }
                    if offset >= upload.bytes {
                        return Err(DriveError::Other {
                            message: "Drive holds every byte but did not finish the upload"
                                .to_owned(),
                        }
                        .into());
                    }
                }
                SessionReply::Gone => {
                    session = self.start_session(upload, sessions).await?;
                    offset = 0;
                    progress = UploadProgress::default();
                }
            }
        }
    }

    /// The saved session of this file and the bytes Drive holds of it, or a new session.
    async fn resume_or_start(
        &self,
        upload: &UploadFile<'_>,
        sessions: &mut SessionBook,
    ) -> Result<(SessionUri, u64), ArchiveError> {
        if let Some(saved) = sessions.saved(upload.relative_path, upload.bytes, upload.sha256) {
            match self.session_status(&saved, upload.bytes).await? {
                SessionReply::Holds(held) if held < upload.bytes => return Ok((saved, held)),
                // A finished or stuck session is not resumed: a new one sends the file again.
                SessionReply::Finished(_) | SessionReply::Holds(_) | SessionReply::Gone => {}
            }
        }
        Ok((self.start_session(upload, sessions).await?, 0))
    }

    async fn start_session(
        &self,
        upload: &UploadFile<'_>,
        sessions: &mut SessionBook,
    ) -> Result<SessionUri, ArchiveError> {
        let metadata = serde_json::json!({ "name": upload.name, "parents": [upload.parent] });
        let media_type = media_type_for(upload.name);
        let response = self
            .call("the call folder", |http| {
                http.post(UPLOAD_URL)
                    // Drive applies `fields` to the reply of the last chunk.
                    .query(&[("uploadType", "resumable"), ("fields", FILE_FIELDS)])
                    .header("X-Upload-Content-Type", media_type)
                    .header("X-Upload-Content-Length", upload.bytes)
                    .timeout(METADATA_TIMEOUT)
                    .json(&metadata)
            })
            .await?;
        let location = response
            .headers()
            .get(LOCATION)
            .and_then(|location| location.to_str().ok())
            .ok_or_else(|| DriveError::Other {
                message: "Drive started an upload but sent no session URI".to_owned(),
            })?;
        let session = SessionUri::parse(location)?;
        sessions.save(
            upload.relative_path,
            SavedSession {
                session_uri: session.clone(),
                bytes: upload.bytes,
                sha256: upload.sha256.to_owned(),
            },
        )?;
        Ok(session)
    }

    /// Sends the chunk at `offset`. The session URI is the credential; no bearer token goes
    /// with it.
    async fn send_chunk(
        &self,
        session: &SessionUri,
        source: &mut LocalSource,
        upload: &UploadFile<'_>,
        offset: u64,
    ) -> Result<SessionReply, ArchiveError> {
        let chunk_bytes = CHUNK_BYTES.min(upload.bytes - offset);
        let chunk = source
            .read_chunk(upload.local_path, offset, chunk_bytes)
            .await?;
        let request = self
            .http
            .put(session.as_url().clone())
            .timeout(transfer_timeout(chunk_bytes));
        let request = if upload.bytes == 0 {
            request
        } else {
            let last_byte = offset + chunk_bytes - 1;
            request.header(
                CONTENT_RANGE,
                format!("bytes {offset}-{last_byte}/{}", upload.bytes),
            )
        };
        let response = request
            .body(chunk)
            .send()
            .await
            .map_err(crate::drive::network_error)?;
        Ok(session_reply(response).await?)
    }

    /// Asks Drive how much of the session it holds, with retries.
    async fn session_status(
        &self,
        session: &SessionUri,
        total_bytes: u64,
    ) -> Result<SessionReply, DriveError> {
        let ask = || async {
            let response = self
                .http
                .put(session.as_url().clone())
                .header(CONTENT_RANGE, format!("bytes */{total_bytes}"))
                .timeout(METADATA_TIMEOUT)
                .send()
                .await
                .map_err(crate::drive::network_error)?;
            session_reply(response).await
        };
        backon::Retryable::retry(ask, retry_policy())
            .when(is_transient)
            .notify(log_retry)
            .await
    }
}

/// A 308 is how a session says "send more"; it is accepted here and nowhere else.
async fn session_reply(response: reqwest::Response) -> Result<SessionReply, DriveError> {
    match response.status() {
        StatusCode::PERMANENT_REDIRECT => Ok(SessionReply::Holds(held_bytes(&response)?)),
        StatusCode::NOT_FOUND | StatusCode::GONE => Ok(SessionReply::Gone),
        status if status.is_success() => Ok(SessionReply::Finished(read_file(response).await?)),
        _ => Err(refusal(response, "the upload session").await),
    }
}

impl LocalSource {
    async fn open(path: &Path) -> Result<Self, ArchiveError> {
        let file = tokio::fs::File::open(path)
            .await
            .map_err(ArchiveError::local_file(path))?;
        Ok(Self {
            file,
            hasher: Sha256::new(),
            hashed_bytes: 0,
        })
    }

    /// The bytes at `offset`. Bytes past the hashed end go into the hash; a resumed session
    /// first hashes the bytes Drive already holds.
    async fn read_chunk(
        &mut self,
        path: &Path,
        offset: u64,
        chunk_bytes: u64,
    ) -> Result<Vec<u8>, ArchiveError> {
        while self.hashed_bytes < offset {
            let prefix_bytes = CHUNK_BYTES.min(offset - self.hashed_bytes);
            let start = self.hashed_bytes;
            let prefix = self.read_at(path, start, prefix_bytes).await?;
            self.absorb(start, &prefix);
        }
        let chunk = self.read_at(path, offset, chunk_bytes).await?;
        self.absorb(offset, &chunk);
        Ok(chunk)
    }

    async fn read_at(
        &mut self,
        path: &Path,
        offset: u64,
        bytes: u64,
    ) -> Result<Vec<u8>, ArchiveError> {
        let mut block = vec![0; usize::try_from(bytes).unwrap_or(usize::MAX)];
        self.file
            .seek(SeekFrom::Start(offset))
            .await
            .map_err(ArchiveError::local_file(path))?;
        self.file
            .read_exact(&mut block)
            .await
            .map_err(ArchiveError::local_file(path))?;
        Ok(block)
    }

    /// Hashes the part of `block` (read at `offset`) past the hashed end. Drive never reports
    /// more than was sent, so `offset` is never past the hashed end.
    fn absorb(&mut self, offset: u64, block: &[u8]) {
        let skip = usize::try_from(self.hashed_bytes.saturating_sub(offset)).unwrap_or(usize::MAX);
        if let Some(fresh) = block.get(skip..) {
            self.hasher.update(fresh);
            self.hashed_bytes += fresh.len() as u64;
        }
    }

    fn sha256(&self) -> String {
        hex(&self.hasher.clone().finalize())
    }
}

/// How far one upload session has come, to end a session that Drive does not advance.
#[derive(Default)]
struct UploadProgress {
    highest_offset: u64,
    chunks_without_progress: u32,
}

impl UploadProgress {
    /// `true` for a new highest byte, so a range that moves back and forth still ends.
    fn record(&mut self, offset: u64) -> Result<bool, DriveError> {
        if offset > self.highest_offset {
            self.highest_offset = offset;
            self.chunks_without_progress = 0;
            return Ok(true);
        }
        self.chunks_without_progress += 1;
        if self.chunks_without_progress < MAX_CHUNKS_WITHOUT_PROGRESS {
            return Ok(false);
        }
        // Retryable: the next run asks the saved session where it stands.
        Err(DriveError::Network {
            message: "the upload range at Drive did not advance".to_owned(),
        })
    }
}

/// `Range: bytes=0-<last>` names the bytes Drive holds; no header means none.
fn held_bytes(response: &reqwest::Response) -> Result<u64, DriveError> {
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

fn local_mismatch(upload: &UploadFile<'_>, field: &'static str) -> ArchiveError {
    ArchiveError::LocalMismatch {
        role: upload.role,
        field,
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
