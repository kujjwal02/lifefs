//! Which file a media request names: a path inside one call folder, of a media kind the player
//! reads.

use std::path::{Component, Path, PathBuf};

use lifefs_core::{MediaLink, MediaTarget};

use super::MediaRequestError;

/// The media kinds the player may read. A file of any other kind in a call folder (notes,
/// transcripts, manifests) is not served.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum MediaKind {
    Mp4,
    M4a,
    Wav,
    Webm,
    Mov,
    Ogg,
    Opus,
    Flac,
    Mp3,
}

impl MediaKind {
    const ALL: [Self; 9] = [
        Self::Mp4,
        Self::M4a,
        Self::Wav,
        Self::Webm,
        Self::Mov,
        Self::Ogg,
        Self::Opus,
        Self::Flac,
        Self::Mp3,
    ];

    fn extension(self) -> &'static str {
        match self {
            Self::Mp4 => "mp4",
            Self::M4a => "m4a",
            Self::Wav => "wav",
            Self::Webm => "webm",
            Self::Mov => "mov",
            Self::Ogg => "ogg",
            Self::Opus => "opus",
            Self::Flac => "flac",
            Self::Mp3 => "mp3",
        }
    }

    pub(super) fn content_type(self) -> &'static str {
        match self {
            Self::Mp4 => "video/mp4",
            Self::M4a => "audio/mp4",
            Self::Wav => "audio/wav",
            Self::Webm => "video/webm",
            Self::Mov => "video/quicktime",
            Self::Ogg | Self::Opus => "audio/ogg",
            Self::Flac => "audio/flac",
            Self::Mp3 => "audio/mpeg",
        }
    }

    pub(super) fn of(path: &Path) -> Result<Self, MediaRequestError> {
        let extension = path
            .extension()
            .and_then(|extension| extension.to_str())
            .ok_or(MediaRequestError::TypeNotAllowed)?;
        Self::ALL
            .into_iter()
            .find(|kind| kind.extension().eq_ignore_ascii_case(extension))
            .ok_or(MediaRequestError::TypeNotAllowed)
    }
}

/// The file a request names, as a canonical path inside its call folder under `calls_dir`.
///
/// # Errors
///
/// Fails when the path is not `<call folder>/<plain components>`, names a file type the player
/// does not read, leaves its call folder through a symlink, or is not a regular file.
pub fn resolve(calls_dir: &Path, request_path: &str) -> Result<PathBuf, MediaRequestError> {
    if request_path.contains(['\\', '\0']) {
        return Err(MediaRequestError::BadPath);
    }
    let (folder_name, relative_path) = request_path
        .split_once('/')
        .ok_or(MediaRequestError::BadPath)?;
    // The link type owns the rule for a call folder name: one plain component, no leading dot.
    MediaLink::new(folder_name, MediaTarget::Folder).map_err(|_| MediaRequestError::BadPath)?;
    if relative_path.is_empty() || !relative_path.split('/').all(is_plain_component) {
        return Err(MediaRequestError::BadPath);
    }
    // Checked before any file system call, so a refused type never reveals whether a file exists.
    MediaKind::of(Path::new(relative_path))?;

    let canonical_calls_dir = calls_dir
        .canonicalize()
        .map_err(|_| MediaRequestError::NotFound)?;
    let canonical_folder = canonical_calls_dir
        .join(folder_name)
        .canonicalize()
        .map_err(|_| MediaRequestError::NotFound)?;
    let canonical_file = canonical_folder
        .join(relative_path)
        .canonicalize()
        .map_err(|_| MediaRequestError::NotFound)?;
    // `canonicalize` follows symlinks, so a link that points out of the folder fails here.
    if !canonical_folder.starts_with(&canonical_calls_dir)
        || canonical_folder == canonical_calls_dir
        || !canonical_file.starts_with(&canonical_folder)
    {
        return Err(MediaRequestError::OutsideCallMedia);
    }
    // A symlink named `x.mp4` may point at a file of another type in the same folder.
    MediaKind::of(&canonical_file)?;
    let is_regular_file = canonical_file
        .metadata()
        .map_err(|_| MediaRequestError::NotFound)?
        .is_file();
    if is_regular_file {
        Ok(canonical_file)
    } else {
        Err(MediaRequestError::NotFound)
    }
}

// One name with no meaning to the file system: not empty, not `.` or `..`, not a root or a drive.
fn is_plain_component(component: &str) -> bool {
    let mut parts = Path::new(component).components();
    let is_one_name = match parts.next() {
        Some(Component::Normal(name)) => name == component,
        Some(
            Component::Prefix(_) | Component::RootDir | Component::CurDir | Component::ParentDir,
        )
        | None => false,
    };
    is_one_name && parts.next().is_none()
}
