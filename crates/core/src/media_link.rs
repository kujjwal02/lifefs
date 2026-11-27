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

/// The prefix of the links lifefs writes.
const LIFEFS_LINK_PREFIX: &str = "lifefs://call/";
/// The prefixes a media link starts with: `lifefs://` in links lifefs writes, `meetingcapture://`
/// in notes meeting-capture wrote. The app registers both schemes.
const LINK_PREFIXES: [&str; 2] = [LIFEFS_LINK_PREFIX, "meetingcapture://call/"];

/// The longest file name APFS and ext4 store.
const MAX_FOLDER_NAME_BYTES: usize = 255;

// The stem's name in a link, as meeting-capture set it.
fn stem_link_name(stem: Stem) -> &'static str {
    match stem {
        Stem::Local => "mic",
        Stem::Remote => "remote",
    }
}

/// What a media link opens in its call folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaTarget {
    Video,
    Stem { number: u32, stem: Stem },
    Folder,
}

/// A clickable link to a call's media, parsed by the app.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MediaLink {
    folder_name: String,
    pub target: MediaTarget,
}

impl MediaLink {
    /// A link into the call folder `folder_name`.
    ///
    /// # Errors
    ///
    /// Fails when `folder_name` is not a plain call folder name.
    pub fn new(folder_name: &str, target: MediaTarget) -> Result<Self, MediaLinkError> {
        check_folder_name(folder_name)?;
        Ok(Self {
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
        let rest = LINK_PREFIXES
            .into_iter()
            .find_map(|prefix| url.strip_prefix(prefix))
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
        Self::new(folder, target)
    }

    #[must_use]
    pub fn folder_name(&self) -> &str {
        &self.folder_name
    }

    /// The call folder under `calls_dir`.
    #[must_use]
    pub fn folder_in(&self, calls_dir: &Path) -> PathBuf {
        calls_dir.join(&self.folder_name)
    }
}

/// The `lifefs://call/<folder>/<target>` URL that [`MediaLink::parse`] reads back.
impl fmt::Display for MediaLink {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{LIFEFS_LINK_PREFIX}{}/", self.folder_name)?;
        match self.target {
            MediaTarget::Video => formatter.write_str("video"),
            MediaTarget::Folder => formatter.write_str("folder"),
            MediaTarget::Stem { number, stem } => {
                write!(formatter, "{}/{number}", stem_link_name(stem))
            }
        }
    }
}

// A call folder name is one path component the app made: a call key and a UTC time. Anything
// else in a link could reach outside the calls folder.
fn check_folder_name(folder_name: &str) -> Result<(), MediaLinkError> {
    let is_plain = !folder_name.is_empty()
        && folder_name.len() <= MAX_FOLDER_NAME_BYTES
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
                "the call folder name must be 1 to 255 bytes of letters, digits, '.', '_' and '-'"
            }
            MediaLinkError::UnknownTarget => {
                "the link must end in /video, /folder, /mic/<segment> or /remote/<segment>"
            }
        })
    }
}

impl std::error::Error for MediaLinkError {}
