//! Resumable bounded transfers; all filesystem-heavy work runs on Tokio's blocking pool.

use crate::{
    catalogue::{Model, ModelCatalogue, ModelId},
    extract::private_dir,
    install_state::{InstallEvent, InstallFailure, InstallStepError, ModelInstall},
};
use futures::StreamExt;
use std::{
    path::{Component, Path, PathBuf},
    sync::Arc,
    time::Duration,
};
use tokio::io::AsyncWriteExt;
use tokio_util::sync::CancellationToken;

mod install_tracker;
mod model_folder;
mod offline;
mod stage;

use install_tracker::InstallTracker;
pub(crate) use model_folder::{installed_folder, is_install_running};
use model_folder::{lock_model, open_partial};
pub use offline::uninstall;
use stage::{Archive, partial_download, stage_and_publish, unpack_space};

/// A downloading state reaches the state file each time this many more bytes arrived.
const STATE_FILE_STEP_BYTES: u64 = 8 * 1024 * 1024;

/// Bounded installation failures; messages never expose response bodies or paths.
#[derive(Debug, thiserror::Error)]
pub enum InstallError {
    /// Unsafe path or unsupported archive entry.
    #[error("The model contains an unsafe path or archive entry.")]
    UnsafePath,
    /// Network URL is not encrypted.
    #[error("Model downloads require HTTPS.")]
    InsecureUrl,
    /// Checksum or exact size mismatch.
    #[error("The model download failed its integrity check.")]
    Integrity,
    /// Free space below the 2.5x reserve.
    #[error("There is not enough free space to install the model.")]
    DiskSpace,
    /// Another process owns this model's installation lock.
    #[error("This model is already being changed by another operation.")]
    Busy,
    /// User cancellation.
    #[error("The model operation was cancelled.")]
    Cancelled,
    /// Bounded archive limits exceeded.
    #[error("The model archive exceeds its installation limits.")]
    ArchiveLimit,
    /// Network failure without the URL or provider response.
    #[error("The model download failed.")]
    Network,
    /// Disk operation failed; the source is kept for typed inspection, not for the user.
    #[error("The model files could not be read or written.")]
    Io(#[from] std::io::Error),
    /// Invalid embedded metadata.
    #[error("The model catalogue is invalid.")]
    Catalogue(#[from] serde_json::Error),
    /// This build's catalogue has no entry for the model, or one the caller cannot use.
    #[error("The model catalogue has no usable entry for {}.", .0.as_str())]
    NotInCatalogue(ModelId),
    /// Blocking task failed.
    #[error("The model operation could not finish.")]
    Task,
    /// The installer sent an event its own lifecycle refuses.
    #[error("The model install reached a state it cannot continue from.")]
    Lifecycle(#[from] InstallStepError),
}

impl InstallError {
    /// The `error.kind` log value of this error. It names no path or URL.
    #[must_use]
    pub const fn kind(&self) -> &'static str {
        match self {
            Self::UnsafePath => "model_files.unsafe_path",
            Self::InsecureUrl => "model_files.insecure_url",
            Self::Integrity => "model_files.integrity",
            Self::DiskSpace => "model_files.disk_space",
            Self::Busy => "model_files.busy",
            Self::Cancelled => "model_files.cancelled",
            Self::ArchiveLimit => "model_files.archive_limit",
            Self::Network => "model_files.network",
            Self::Io(_) => "model_files.io",
            Self::Catalogue(_) => "model_files.catalogue",
            Self::NotInCatalogue(_) => "model_files.not_in_catalogue",
            Self::Task => "model_files.task",
            Self::Lifecycle(_) => "model_files.lifecycle",
        }
    }

    /// The failure kind of this error, in the state file and in `installed_model`.
    pub(crate) fn failure(&self) -> InstallFailure {
        match self {
            Self::UnsafePath | Self::ArchiveLimit | Self::InsecureUrl => {
                InstallFailure::UnsafeFiles
            }
            Self::Integrity => InstallFailure::Integrity,
            Self::DiskSpace => InstallFailure::DiskSpace,
            Self::Network => InstallFailure::Network,
            Self::Io(_) => InstallFailure::Disk,
            Self::Busy
            | Self::Cancelled
            | Self::Catalogue(_)
            | Self::NotInCatalogue(_)
            | Self::Task
            | Self::Lifecycle(_) => InstallFailure::Internal,
        }
    }
}

/// Called with each new state of the install. It must be quick and must not block.
pub type InstallProgress = Arc<dyn Fn(ModelInstall) + Send + Sync>;

pub(crate) fn check_cancel(cancel: &CancellationToken) -> Result<(), InstallError> {
    if cancel.is_cancelled() {
        Err(InstallError::Cancelled)
    } else {
        Ok(())
    }
}

/// Validate a portable relative path. No traversal, drive syntax, hidden components or aliases.
pub(crate) fn safe_relative(value: &str) -> Result<PathBuf, InstallError> {
    if value.is_empty()
        || value.len() > 1024
        || value.contains(['\\', ':'])
        || value.bytes().any(|b| b < 32)
    {
        return Err(InstallError::UnsafePath);
    }
    let path = Path::new(value);
    for part in value.trim_end_matches('/').split('/') {
        if part.is_empty() || part.starts_with('.') || part.ends_with(['.', ' ']) {
            return Err(InstallError::UnsafePath);
        }
    }
    if !path
        .components()
        .all(|component| matches!(component, Component::Normal(_)))
    {
        return Err(InstallError::UnsafePath);
    }
    Ok(path.to_path_buf())
}

/// Installs `id` into the models directory `dir` and reports each state to `progress`. A model
/// already complete on disk is left as it is.
///
/// # Errors
///
/// Returns `InstallError`; the state file then holds `Failed` or `Cancelled`, except for `Busy`,
/// where the other installer owns the state.
pub async fn install(
    id: ModelId,
    dir: &Path,
    progress: InstallProgress,
) -> Result<(), InstallError> {
    Installer::new(dir)?
        .install(id, CancellationToken::new(), progress)
        .await
}

/// Where an install takes the model archive from.
enum ArchiveSource {
    /// The pinned HTTPS URL, through the resumable partial file in the models directory.
    Download,
    /// A file already on this Mac, such as a copy kept from an earlier download.
    LocalFile(PathBuf),
}

/// Explicit model installation into one models directory.
#[derive(Clone)]
pub struct Installer {
    dir: PathBuf,
    client: reqwest::Client,
}

impl Installer {
    /// Create an HTTPS-only client; no request is made until `install`.
    ///
    /// # Errors
    ///
    /// Returns `InstallError::Network` when the HTTP client cannot be built.
    pub fn new(dir: impl AsRef<Path>) -> Result<Self, InstallError> {
        let client = reqwest::Client::builder()
            .https_only(true)
            .connect_timeout(Duration::from_secs(20))
            .read_timeout(Duration::from_secs(30))
            .redirect(reqwest::redirect::Policy::limited(5))
            .build()
            .map_err(|_| InstallError::Network)?;
        Ok(Self {
            dir: dir.as_ref().to_path_buf(),
            client,
        })
    }

    /// Download, hash, stage, validate and atomically publish a model. A cancel keeps the partial
    /// download, and the next install resumes it.
    ///
    /// # Errors
    ///
    /// Returns `InstallError`, as `install` does.
    pub async fn install(
        &self,
        id: ModelId,
        cancel: CancellationToken,
        progress: InstallProgress,
    ) -> Result<(), InstallError> {
        self.install_from(id, ArchiveSource::Download, cancel, progress)
            .await
    }

    /// Verifies a model archive already on this Mac against the pinned size and SHA-256, then
    /// stages and publishes it as `install` does. The archive file is read only, never moved or
    /// deleted.
    ///
    /// # Errors
    ///
    /// Returns `InstallError`, as `install` does; `Integrity` when the file is not the pinned one.
    pub async fn install_from_archive(
        &self,
        id: ModelId,
        archive: &Path,
        cancel: CancellationToken,
        progress: InstallProgress,
    ) -> Result<(), InstallError> {
        let source = ArchiveSource::LocalFile(archive.to_path_buf());
        self.install_from(id, source, cancel, progress).await
    }

    async fn install_from(
        &self,
        id: ModelId,
        source: ArchiveSource,
        cancel: CancellationToken,
        progress: InstallProgress,
    ) -> Result<(), InstallError> {
        let model = ModelCatalogue::pinned()?
            .model(id)
            .cloned()
            .ok_or(InstallError::NotInCatalogue(id))?;
        if !model.url.starts_with("https://") {
            return Err(InstallError::InsecureUrl);
        }
        let dir = self.dir.clone();
        let (root, lock) = tokio::task::spawn_blocking(move || {
            private_dir(&dir)?;
            let root = dir.canonicalize()?;
            let lock = lock_model(&root, id)?;
            Ok::<_, InstallError>((root, Arc::new(lock)))
        })
        .await
        .map_err(|_| InstallError::Task)??;
        let tracker = InstallTracker::start(&root, id, progress);
        let outcome = self
            .install_locked(model, root, source, &cancel, Arc::clone(&tracker))
            .await;
        match &outcome {
            Ok(()) => {}
            Err(InstallError::Cancelled) => tracker.apply(InstallEvent::Cancelled)?,
            Err(error) => tracker.apply(InstallEvent::Failed(error.failure()))?,
        }
        // The lock outlives the last state write, so a reader never takes a live install for a
        // killed one.
        drop(lock);
        outcome
    }

    async fn install_locked(
        &self,
        model: Model,
        root: PathBuf,
        source: ArchiveSource,
        cancel: &CancellationToken,
        tracker: Arc<InstallTracker>,
    ) -> Result<(), InstallError> {
        let (found_root, found_model) = (root.clone(), model.clone());
        let found =
            tokio::task::spawn_blocking(move || installed_folder(&found_root, &found_model))
                .await
                .map_err(|_| InstallError::Task)??;
        if found.is_some() {
            return tracker.apply(InstallEvent::FoundOnDisk);
        }
        tracker.apply(InstallEvent::Started {
            total_bytes: model.size,
        })?;
        let archive = match source {
            ArchiveSource::Download => {
                let partial = partial_download(&root, &model).await?;
                check_cancel(cancel)?;
                self.transfer(&model, &partial, cancel, &tracker).await?;
                Archive::Downloaded(partial)
            }
            ArchiveSource::LocalFile(path) => {
                unpack_space(&root, &model).await?;
                Archive::CallerFile(path)
            }
        };
        tracker.apply(InstallEvent::DownloadComplete)?;
        let token = cancel.clone();
        tokio::task::spawn_blocking(move || stage_and_publish(&root, &model, &archive, &token))
            .await
            .map_err(|_| InstallError::Task)??;
        tracker.apply(InstallEvent::Published)
    }

    async fn transfer(
        &self,
        model: &Model,
        partial: &Path,
        cancel: &CancellationToken,
        tracker: &InstallTracker,
    ) -> Result<(), InstallError> {
        let offset = tokio::fs::metadata(partial)
            .await
            .map_or(0, |meta| meta.len());
        if offset == model.size {
            return Ok(());
        }
        let mut request = self.client.get(&model.url);
        if offset > 0 {
            request = request.header(reqwest::header::RANGE, format!("bytes={offset}-"));
        }
        let response = tokio::select! {
            () = cancel.cancelled() => return Err(InstallError::Cancelled),
            sent = request.send() => sent.map_err(|_| InstallError::Network)?,
        };
        let append = response.status() == reqwest::StatusCode::PARTIAL_CONTENT;
        if append {
            let expected = format!("bytes {offset}-{}/{}", model.size - 1, model.size);
            if response
                .headers()
                .get(reqwest::header::CONTENT_RANGE)
                .and_then(|v| v.to_str().ok())
                != Some(expected.as_str())
            {
                return Err(InstallError::Integrity);
            }
        } else if response.status() != reqwest::StatusCode::OK {
            return Err(InstallError::Network);
        }
        let mut received = if append { offset } else { 0 };
        let mut output = tokio::fs::File::from_std(open_partial(partial, append)?);
        let mut stream = response.bytes_stream();
        loop {
            let next = tokio::select! {
                () = cancel.cancelled() => { output.flush().await?; return Err(InstallError::Cancelled); },
                next = stream.next() => next,
            };
            let Some(bytes) = next else { break };
            let bytes = bytes.map_err(|_| InstallError::Network)?;
            received = received
                .checked_add(bytes.len() as u64)
                .ok_or(InstallError::Integrity)?;
            if received > model.size {
                return Err(InstallError::Integrity);
            }
            output.write_all(&bytes).await?;
            tracker.apply(InstallEvent::BytesReceived {
                received_bytes: received,
                total_bytes: model.size,
            })?;
        }
        output.sync_all().await?;
        if received != model.size {
            return Err(InstallError::Integrity);
        }
        Ok(())
    }
}
