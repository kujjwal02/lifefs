//! Resumable bounded transfers; all filesystem-heavy work runs on Tokio's blocking pool.

use crate::{
    catalogue::{Model, ModelCatalogue, ModelId},
    extract::{extract, private_dir, verify},
    install_state::{
        InstallEvent, InstallFailure, InstallStepError, ModelInstall, read_state, step, write_state,
    },
};
use futures::StreamExt;
use std::{
    fs::{self, File, OpenOptions},
    os::unix::fs::OpenOptionsExt,
    path::{Component, Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::io::AsyncWriteExt;
use tokio_util::sync::CancellationToken;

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
    /// Blocking task failed.
    #[error("The model operation could not finish.")]
    Task,
    /// The installer sent an event its own lifecycle refuses.
    #[error("The model install reached a state it cannot continue from.")]
    Lifecycle(#[from] InstallStepError),
}

impl InstallError {
    /// What the state file records for this error.
    fn failure(&self) -> InstallFailure {
        match self {
            Self::UnsafePath | Self::ArchiveLimit | Self::InsecureUrl => {
                InstallFailure::UnsafeFiles
            }
            Self::Integrity => InstallFailure::Integrity,
            Self::DiskSpace => InstallFailure::DiskSpace,
            Self::Network => InstallFailure::Network,
            Self::Io(_) => InstallFailure::Disk,
            Self::Busy | Self::Cancelled | Self::Catalogue(_) | Self::Task | Self::Lifecycle(_) => {
                InstallFailure::Internal
            }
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
        let model = ModelCatalogue::pinned()?
            .model(id)
            .cloned()
            .ok_or(InstallError::Task)?;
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
        let tracker = Arc::new(InstallTracker {
            dir: root.clone(),
            id,
            states: Mutex::new(TrackedStates {
                current: match read_state(&root, id) {
                    // The files decide `Installed`: when they are gone the install starts
                    // over, and when they are there `FoundOnDisk` says so again.
                    ModelInstall::Installed | ModelInstall::NotInstalled => {
                        ModelInstall::NotInstalled
                    }
                    unfinished @ (ModelInstall::Downloading { .. }
                    | ModelInstall::Verifying
                    | ModelInstall::Failed { .. }
                    | ModelInstall::Cancelled) => unfinished,
                },
                persisted_bytes: 0,
            }),
            progress,
        });
        let outcome = self
            .install_locked(model, root, &cancel, Arc::clone(&tracker))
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
        let (space_root, metadata) = (root.clone(), model.clone());
        let partial = tokio::task::spawn_blocking(move || {
            safe_relative(metadata.id.as_str())?;
            if fs2::available_space(&space_root)? < metadata.size.saturating_mul(5).div_ceil(2) {
                return Err(InstallError::DiskSpace);
            }
            let partial = space_root.join(format!(".{}.part", metadata.id.as_str()));
            resumable(&partial, metadata.size)?;
            Ok(partial)
        })
        .await
        .map_err(|_| InstallError::Task)??;
        check_cancel(cancel)?;
        self.transfer(&model, &partial, cancel, &tracker).await?;
        tracker.apply(InstallEvent::DownloadComplete)?;
        let token = cancel.clone();
        tokio::task::spawn_blocking(move || {
            if let Err(error) = verify(&partial, &model, &token) {
                if !matches!(error, InstallError::Cancelled) {
                    fs::remove_file(&partial)?;
                }
                return Err(error);
            }
            let stage = tempfile::Builder::new()
                .prefix(".install-")
                .tempdir_in(&root)?;
            private_dir(stage.path())?;
            extract(&partial, stage.path(), &model, &token)?;
            check_cancel(&token)?;
            publish(&root, stage.path(), &model)?;
            fs::remove_file(partial)?;
            Ok(())
        })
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
        let file = OpenOptions::new()
            .write(true)
            .create(true)
            .append(append)
            .truncate(!append)
            .mode(0o600)
            .open(partial)?;
        let mut output = tokio::fs::File::from_std(file);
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

/// The one writer of a model's state: it steps the lifecycle, saves it and tells the caller.
struct InstallTracker {
    dir: PathBuf,
    id: ModelId,
    states: Mutex<TrackedStates>,
    progress: InstallProgress,
}

struct TrackedStates {
    current: ModelInstall,
    /// The received byte count of the last `Downloading` state written to the state file.
    persisted_bytes: u64,
}

impl InstallTracker {
    fn apply(&self, event: InstallEvent) -> Result<(), InstallError> {
        let next = {
            let mut states = self.states.lock().map_err(|_| InstallError::Task)?;
            let next = step(&states.current, &event)?;
            let is_due = match next {
                ModelInstall::Downloading { received_bytes, .. } => {
                    received_bytes == 0
                        || received_bytes.saturating_sub(states.persisted_bytes)
                            >= STATE_FILE_STEP_BYTES
                }
                ModelInstall::NotInstalled
                | ModelInstall::Verifying
                | ModelInstall::Installed
                | ModelInstall::Failed { .. }
                | ModelInstall::Cancelled => true,
            };
            if is_due {
                write_state(&self.dir, self.id, next)?;
                if let ModelInstall::Downloading { received_bytes, .. } = next {
                    states.persisted_bytes = received_bytes;
                }
            }
            states.current = next;
            next
        };
        (self.progress)(next);
        Ok(())
    }
}

/// Accept a resumable partial download, or remove one longer than its expected size.
fn resumable(partial: &Path, size: u64) -> Result<(), InstallError> {
    if let Ok(meta) = fs::symlink_metadata(partial) {
        if !meta.is_file() || meta.file_type().is_symlink() {
            return Err(InstallError::UnsafePath);
        }
        if meta.len() > size {
            fs::remove_file(partial)?;
        }
    }
    Ok(())
}

/// Move a complete staging folder into place; never replaces an installed model.
fn publish(root: &Path, stage: &Path, model: &Model) -> Result<PathBuf, InstallError> {
    let destination = root.join(safe_relative(model.id.as_str())?);
    if destination.exists() {
        return Err(InstallError::Busy);
    }
    fs::rename(stage, &destination)?;
    File::open(root)?.sync_all()?;
    Ok(destination)
}

fn lock_path(root: &Path, id: ModelId) -> PathBuf {
    root.join(format!(".{}.lock", id.as_str()))
}

fn lock_model(root: &Path, id: ModelId) -> Result<File, InstallError> {
    let path = lock_path(root, id);
    if fs::symlink_metadata(&path).is_ok_and(|m| !m.is_file() || m.file_type().is_symlink()) {
        return Err(InstallError::UnsafePath);
    }
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .open(path)?;
    fs2::FileExt::try_lock_exclusive(&file).map_err(|_| InstallError::Busy)?;
    Ok(file)
}

/// Whether some process holds the install lock of `id` now. Creates nothing.
pub(crate) fn is_install_running(root: &Path, id: ModelId) -> bool {
    let path = lock_path(root, id);
    if !fs::symlink_metadata(&path).is_ok_and(|m| m.is_file()) {
        return false;
    }
    let Ok(file) = OpenOptions::new().read(true).open(path) else {
        return false;
    };
    // A lock taken here is released when `file` drops at the end of this function.
    fs2::FileExt::try_lock_exclusive(&file).is_err()
}

/// The validated folder of an installed model, or `None`. Symlinks are never installations.
pub(crate) fn installed_folder(
    root: &Path,
    model: &Model,
) -> Result<Option<PathBuf>, InstallError> {
    let destination = root.join(safe_relative(model.id.as_str())?);
    let metadata = match fs::symlink_metadata(&destination) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    if !metadata.is_dir() || metadata.file_type().is_symlink() {
        return Err(InstallError::UnsafePath);
    }
    let canonical = destination.canonicalize()?;
    if !canonical.starts_with(root.canonicalize()?) {
        return Err(InstallError::UnsafePath);
    }
    for expected in &model.files {
        let file = destination.join(safe_relative(expected)?);
        let Ok(metadata) = fs::symlink_metadata(&file) else {
            return Ok(None);
        };
        if !metadata.is_file()
            || metadata.len() == 0
            || !file.canonicalize()?.starts_with(&canonical)
        {
            return Ok(None);
        }
    }
    Ok(Some(destination))
}
