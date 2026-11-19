//! A clickable link to a call's media. Lifted from meeting-capture
//! `crates/call-folder/src/media.rs`.
//!
//! A link is `lifefs://call/<folder>/<target>`, where the target is `video`, `folder`,
//! `mic/<segment>` or `remote/<segment>`. The link names the folder, not a path, so it works on
//! any machine and after the app's data folder moves. The app resolves it when it is clicked.
//! Notes that meeting-capture wrote carry `meetingcapture://call/...`; both schemes parse.

use std::fmt;
use std::path::{Path, PathBuf};

use crate::{Stem, VariantArray};

/// The call's playable file, in its call folder. Only a meeting-capture call folder has one.
pub const VIDEO_FILE_NAME: &str = "call.mp4";

/// The URL scheme a media link carries. The app registers both.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MediaLinkScheme {
    /// `lifefs://`, in every link lifefs writes.
    Lifefs,
    /// `meetingcapture://`, in notes meeting-capture wrote.
    MeetingCapture,
}

impl MediaLinkScheme {
    pub const ALL: [Self; 2] = [Self::Lifefs, Self::MeetingCapture];

    /// The scheme name, with no `://`.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Lifefs => "lifefs",
            Self::MeetingCapture => "meetingcapture",
        }
    }

    fn link_prefix(self) -> &'static str {
        match self {
            Self::Lifefs => "lifefs://call/",
            Self::MeetingCapture => "meetingcapture://call/",
        }
    }
}

// The stem's name in a link and in a stem file name, as meeting-capture's stem writer set them.
fn stem_link_name(stem: Stem) -> &'static str {
    match stem {
        Stem::Local => "mic",
        Stem::Remote => "remote",
    }
}

/// The stem's file name in segment `number`, such as `001-mic.wav`.
#[must_use]
pub fn stem_file_name(stem: Stem, number: u32) -> String {
    format!("{number:03}-{}.wav", stem_link_name(stem))
}

/// What a media link opens in its call folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaTarget {
    Video,
    Stem { number: u32, stem: Stem },
    Folder,
}

/// A clickable link to a call's media. Built by the note writer, parsed by the app.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MediaLink {
    scheme: MediaLinkScheme,
    folder_name: String,
    pub target: MediaTarget,
}

impl MediaLink {
    /// A `lifefs://` link into the call folder `folder_name`.
    ///
    /// # Errors
    ///
    /// Fails when `folder_name` is not a plain call folder name.
    pub fn new(folder_name: &str, target: MediaTarget) -> Result<Self, MediaLinkError> {
        Self::with_scheme(MediaLinkScheme::Lifefs, folder_name, target)
    }

    fn with_scheme(
        scheme: MediaLinkScheme,
        folder_name: &str,
        target: MediaTarget,
    ) -> Result<Self, MediaLinkError> {
        check_folder_name(folder_name)?;
        Ok(Self {
            scheme,
            folder_name: folder_name.to_owned(),
            target,
        })
    }

    /// Reads a `lifefs://call/<folder>/<target>` or `meetingcapture://call/<folder>/<target>`
    /// URL.
    ///
    /// # Errors
    ///
    /// Fails with what is wrong in the URL and the forms it may take.
    pub fn parse(url: &str) -> Result<Self, MediaLinkError> {
        let (scheme, rest) = MediaLinkScheme::ALL
            .into_iter()
            .find_map(|scheme| Some((scheme, url.strip_prefix(scheme.link_prefix())?)))
            .ok_or(MediaLinkError::NotAMediaLink)?;
        let parts: Vec<&str> = rest.trim_end_matches('/').split('/').collect();
        let (folder, target) = match parts.as_slice() {
            [folder, "video"] => (folder, MediaTarget::Video),
            [folder, "folder"] => (folder, MediaTarget::Folder),
            [folder, stem, number] => {
                let stem = Stem::VARIANTS
                    .iter()
                    .copied()
                    .find(|known| stem_link_name(*known) == *stem)
                    .ok_or(MediaLinkError::UnknownTarget)?;
                let number = number
                    .parse::<u32>()
                    .ok()
                    .filter(|number| *number > 0)
                    .ok_or(MediaLinkError::UnknownTarget)?;
                (folder, MediaTarget::Stem { number, stem })
            }
            _ => return Err(MediaLinkError::UnknownTarget),
        };
        Self::with_scheme(scheme, folder, target)
    }

    /// A link to another target in the same call folder.
    #[must_use]
    pub fn with_target(&self, target: MediaTarget) -> Self {
        Self {
            scheme: self.scheme,
            folder_name: self.folder_name.clone(),
            target,
        }
    }

    #[must_use]
    pub fn scheme(&self) -> MediaLinkScheme {
        self.scheme
    }

    #[must_use]
    pub fn folder_name(&self) -> &str {
        &self.folder_name
    }

    /// The link as text, in the scheme it was built or parsed with.
    #[must_use]
    pub fn url(&self) -> String {
        let target = match self.target {
            MediaTarget::Video => "video".to_owned(),
            MediaTarget::Folder => "folder".to_owned(),
            MediaTarget::Stem { number, stem } => format!("{}/{number}", stem_link_name(stem)),
        };
        format!("{}{}/{target}", self.scheme.link_prefix(), self.folder_name)
    }

    /// The call folder under `calls_dir`.
    #[must_use]
    pub fn folder_in(&self, calls_dir: &Path) -> PathBuf {
        calls_dir.join(&self.folder_name)
    }

    /// The file or folder the link opens, under `calls_dir`.
    #[must_use]
    pub fn path_in(&self, calls_dir: &Path) -> PathBuf {
        let folder = self.folder_in(calls_dir);
        match self.target {
            MediaTarget::Video => folder.join(VIDEO_FILE_NAME),
            MediaTarget::Stem { number, stem } => folder.join(stem_file_name(stem, number)),
            MediaTarget::Folder => folder,
        }
    }
}

// A call folder name is one path component the app made: a call key and a UTC time. Anything
// else in a link could reach outside the calls folder.
fn check_folder_name(folder_name: &str) -> Result<(), MediaLinkError> {
    let is_plain = !folder_name.is_empty()
        && !folder_name.starts_with('.')
        && folder_name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte));
    if is_plain {
        Ok(())
    } else {
        Err(MediaLinkError::BadFolderName)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaLinkError {
    NotAMediaLink,
    BadFolderName,
    UnknownTarget,
}

impl fmt::Display for MediaLinkError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            MediaLinkError::NotAMediaLink => {
                "the link does not start with lifefs://call/ or meetingcapture://call/"
            }
            MediaLinkError::BadFolderName => {
                "the call folder name may hold only letters, digits, '.', '_' and '-'"
            }
            MediaLinkError::UnknownTarget => {
                "the link must end in /video, /folder, /mic/<segment> or /remote/<segment>"
            }
        })
    }
}

impl std::error::Error for MediaLinkError {}
