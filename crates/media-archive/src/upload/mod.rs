//! The resumable upload of one file, from mc `drive.rs` (`upload`:455, `put_session`:618). The
//! file is hashed while it is sent, so it is read once, and a change after finalize shows as a
//! local mismatch. A session outlives a killed run through the [`SessionBook`], so the next run
//! goes on from the bytes Drive holds.

use std::path::Path;
use std::time::Duration;

use backon::BackoffBuilder as _;
use lifefs_core::{DriveFileId, MediaPath, MediaRole, Sha256Hex};
use reqwest::StatusCode;
use reqwest::header::{CONTENT_RANGE, LOCATION, RANGE};

use crate::drive::{DriveClient, METADATA_TIMEOUT, is_transient, log_retry, refusal, retry_policy};
use crate::drive_files::{
    FILE_FIELDS, RemoteFile, SOURCE_BYTES_PROPERTY, SOURCE_SHA256_PROPERTY, read_file,
};
use crate::error::{ArchiveError, DriveError};
use crate::sessions::{SavedSession, SessionBook, SessionUri};

mod local_source;

use local_source::LocalSource;

const UPLOAD_URL: &str = "https://www.googleapis.com/upload/drive/v3/files";
/// Drive takes chunks in multiples of 256 KiB; 8 MiB keeps one chunk in memory.
const CHUNK_BYTES: u64 = 32 * 256 * 1024;
const TRANSFER_BASE_TIMEOUT: Duration = Duration::from_secs(60);
/// A slower link than this fails the chunk, so a stalled send cannot hang the job.
const MIN_TRANSFER_BYTES_PER_SEC: u64 = 64 * 1024;
/// Drive may report a lower range once after a fault. More sent chunks than this with no new
/// byte held means the session is stuck, and the job must end. Faults with no chunk reply are
/// bounded by the retry policy instead.
const MAX_CHUNKS_WITHOUT_PROGRESS: u32 = 3;
/// Each new session sends the file from byte 0, so a Drive that keeps dropping sessions ends the
/// run after this many; the next run starts again.
const MAX_SESSION_RESTARTS: u32 = 2;

/// One manifest file to send.
pub(crate) struct UploadFile<'a> {
    pub local_path: &'a Path,
    /// The path inside the call folder: the key of its saved session.
    pub relative_path: &'a MediaPath,
    pub name: &'a str,
    pub parent: &'a DriveFileId,
    pub role: MediaRole,
    pub bytes: u64,
    /// Of the bytes to send: the manifest's, or the staged FLAC's.
    pub sha256: &'a Sha256Hex,
    /// For a staged FLAC, the stem it decodes to. Drive keeps it with the file.
    pub flac_of: Option<SourceStamp<'a>>,
}

/// The size and SHA-256 of the manifest file a FLAC decodes to.
#[derive(Debug, Clone, Copy)]
pub(crate) struct SourceStamp<'a> {
    pub bytes: u64,
    pub sha256: &'a Sha256Hex,
}

/// Where an upload starts.
enum Resume {
    /// A killed run's session finished with the manifest's bytes in the right folder.
    Finished(RemoteFile),
    At {
        session: SessionUri,
        offset: u64,
    },
}

/// What Drive said to one request on a session.
enum SessionReply {
    Finished(RemoteFile),
    /// Drive holds the bytes before this offset.
    Holds(u64),
    /// Drive dropped the session (404 or 410); a new one starts from byte 0.
    Gone,
}

impl DriveClient {
    /// Uploads `upload` into its Drive folder and returns what Drive reports for the finished
    /// file. The local file is only read. A finished file whose bytes differ from `upload.sha256`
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
        let (session, offset) = match self.resume_or_start(upload, sessions).await? {
            Resume::Finished(stored) => {
                sessions.finish(upload.relative_path)?;
                return Ok(stored);
            }
            Resume::At { session, offset } => (session, offset),
        };
        let mut source = LocalSource::open(upload.local_path).await?;
        let stored = self
            .send_file(upload, sessions, &mut source, session, offset)
            .await?;
        sessions.finish(upload.relative_path)?;
        if source.sha256() != *upload.sha256 {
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
        mut session: SessionUri,
        mut offset: u64,
    ) -> Result<RemoteFile, ArchiveError> {
        let mut progress = UploadProgress::default();
        let mut backoff = retry_policy().build();
        let mut session_restarts = 0;
        loop {
            let (reply, is_chunk_reply) =
                match self.send_chunk(&session, source, upload, offset).await {
                    Ok(reply) => (reply, true),
                    Err(ArchiveError::Drive(error)) if is_transient(&error) => {
                        let Some(wait) = backoff.next() else {
                            return Err(error.into());
                        };
                        log_retry(&error, wait);
                        tokio::time::sleep(wait).await;
                        (self.session_status(&session, upload.bytes).await?, false)
                    }
                    Err(error) => return Err(error),
                };
            match reply {
                SessionReply::Finished(stored) => return Ok(stored),
                SessionReply::Holds(held) => {
                    offset = held;
                    if progress.record(offset, is_chunk_reply)? {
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
                    session_restarts += 1;
                    if session_restarts > MAX_SESSION_RESTARTS {
                        // Retryable: the next run starts a new session.
                        return Err(DriveError::Network {
                            message: "Drive kept dropping the upload session".to_owned(),
                        }
                        .into());
                    }
                    session = self.start_session(upload, sessions).await?;
                    offset = 0;
                    progress = UploadProgress::default();
                }
            }
        }
    }

    /// The saved session of this file and the bytes Drive holds of it, the file a killed run
    /// finished, or a new session.
    async fn resume_or_start(
        &self,
        upload: &UploadFile<'_>,
        sessions: &mut SessionBook,
    ) -> Result<Resume, ArchiveError> {
        if let Some(saved) = sessions.saved(upload) {
            match self.session_status(&saved, upload.bytes).await? {
                SessionReply::Holds(held) if held < upload.bytes => {
                    return Ok(Resume::At {
                        session: saved,
                        offset: held,
                    });
                }
                SessionReply::Finished(stored)
                    if stored.has_content(upload.bytes, upload.sha256)
                        && stored.parents.contains(upload.parent) =>
                {
                    return Ok(Resume::Finished(stored));
                }
                // A stuck session, or a finished one with other bytes or in another folder, is
                // not resumed: a new one sends the file again.
                SessionReply::Finished(_) | SessionReply::Holds(_) | SessionReply::Gone => {}
            }
        }
        Ok(Resume::At {
            session: self.start_session(upload, sessions).await?,
            offset: 0,
        })
    }

    async fn start_session(
        &self,
        upload: &UploadFile<'_>,
        sessions: &mut SessionBook,
    ) -> Result<SessionUri, ArchiveError> {
        // A reader with the manifest alone, as the server's player, finds the FLAC of a stem by
        // its app properties. They are this app's claim, so no delete rests on them.
        let metadata = match upload.flac_of {
            None => serde_json::json!({ "name": upload.name, "parents": [upload.parent] }),
            Some(source) => serde_json::json!({
                "name": upload.name,
                "parents": [upload.parent],
                "appProperties": {
                    SOURCE_BYTES_PROPERTY: source.bytes.to_string(),
                    SOURCE_SHA256_PROPERTY: source.sha256.as_str(),
                },
            }),
        };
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
                parent: upload.parent.clone(),
                bytes: upload.bytes,
                sha256: upload.sha256.clone(),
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

/// How far one upload session has come, to end a session that Drive does not advance.
#[derive(Default)]
struct UploadProgress {
    highest_offset: u64,
    chunks_without_progress: u32,
}

impl UploadProgress {
    /// `true` for a new highest byte, so a range that moves back and forth still ends. Only a
    /// reply to a sent chunk counts against the session: a status read after a fault sent
    /// nothing.
    fn record(&mut self, offset: u64, is_chunk_reply: bool) -> Result<bool, DriveError> {
        if offset > self.highest_offset {
            self.highest_offset = offset;
            self.chunks_without_progress = 0;
            return Ok(true);
        }
        if !is_chunk_reply {
            return Ok(false);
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
        Some("wav") => "audio/wav",
        Some("flac") => "audio/flac",
        Some("json") => "application/json",
        Some(_) | None => "application/octet-stream",
    }
}
