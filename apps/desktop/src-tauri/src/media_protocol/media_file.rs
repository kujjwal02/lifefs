//! Which file a media request names: a path inside one call folder, of a media kind the player
//! reads.

use std::ffi::OsStr;
use std::path::{Component, Path};

use lifefs_core::{MediaLink, MediaTarget};

use super::MediaRequestError;
use crate::call_folder_file::{CallFolderFile, OpenRefusal};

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

    fn of(path: &Path) -> Result<Self, MediaRequestError> {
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

/// The file a request names: `<call folder>/<relative path>`, in plain components, of a kind
/// the player reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct RequestedFile<'request> {
    folder_name: &'request str,
    relative_path: &'request str,
    kind: MediaKind,
}

impl<'request> RequestedFile<'request> {
    /// # Errors
    ///
    /// `BadPath` when the path is not `<call folder>/<plain components>`, `TypeNotAllowed` when
    /// it names a file type the player does not read.
    pub(super) fn parse(request_path: &'request str) -> Result<Self, MediaRequestError> {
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
        // Checked before any file system call, so a refused type never reveals whether a file
        // exists.
        let kind = MediaKind::of(Path::new(relative_path))?;
        Ok(Self {
            folder_name,
            relative_path,
            kind,
        })
    }

    pub(super) fn kind(&self) -> MediaKind {
        self.kind
    }

    /// Opens the file under `calls_dir`. No symlink below `calls_dir` is followed, so the name
    /// checked here is the file read, and its kind is the kind of its own name.
    ///
    /// # Errors
    ///
    /// `NotFound` when no regular file is at the path, `SymlinkInPath` when a component is a
    /// symlink.
    pub(super) fn open(&self, calls_dir: &Path) -> Result<CallFolderFile, MediaRequestError> {
        let components: Vec<&OsStr> = std::iter::once(self.folder_name)
            .chain(self.relative_path.split('/'))
            .map(OsStr::new)
            .collect();
        CallFolderFile::open(calls_dir, &components).map_err(|refusal| match refusal {
            OpenRefusal::Missing | OpenRefusal::NotAFile => MediaRequestError::NotFound,
            OpenRefusal::SymlinkInPath => MediaRequestError::SymlinkInPath,
        })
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
