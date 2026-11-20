//! The values a main window target carries across IPC: a call folder, a meeting and the call
//! file to play. Each is checked once, when the command's arguments are read, so a bad value
//! never reaches the window URL, an event or a server path.

use lifefs_core::{MediaLink, MediaTarget, Stem};
use serde::{Deserialize, Serialize};

/// Why a main window target was refused. The message names the field and its valid form, never
/// the value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum MainViewIdError {
    #[error(
        "folder_name must be one call folder name of 1 to 255 bytes: ASCII letters, digits, '.', '_' or '-', with no leading '.'"
    )]
    FolderName,
    #[error(
        "meeting_id must be a UUID in the form xxxxxxxx-xxxx-xxxx-xxxx-xxxxxxxxxxxx (hex digits)"
    )]
    MeetingId,
}

/// The name of one call folder under the call media folder.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(try_from = "String", into = "String")]
#[specta(transparent)]
pub struct CallFolderName(String);

impl CallFolderName {
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl From<&MediaLink> for CallFolderName {
    // A parsed link has already passed the folder rule.
    fn from(link: &MediaLink) -> Self {
        Self(link.folder_name().to_owned())
    }
}

impl TryFrom<String> for CallFolderName {
    type Error = MainViewIdError;

    fn try_from(folder_name: String) -> Result<Self, Self::Error> {
        // The link type owns the rule for a call folder name, so the two never differ.
        MediaLink::new(&folder_name, MediaTarget::Folder)
            .map_err(|_| MainViewIdError::FolderName)?;
        Ok(Self(folder_name))
    }
}

impl From<CallFolderName> for String {
    fn from(folder_name: CallFolderName) -> Self {
        folder_name.0
    }
}

/// A meeting's id: a UUID in its hyphenated text form.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(try_from = "String", into = "String")]
#[specta(transparent)]
pub struct MeetingId(String);

impl MeetingId {
    /// The lengths of a UUID's hex groups, in order.
    const GROUP_DIGITS: [usize; 5] = [8, 4, 4, 4, 12];

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for MeetingId {
    type Error = MainViewIdError;

    // The `uuid` crate is not a dependency of this crate; the form is fixed and small.
    fn try_from(meeting_id: String) -> Result<Self, Self::Error> {
        let mut groups = meeting_id.split('-');
        let is_uuid = Self::GROUP_DIGITS.into_iter().all(|digits| {
            groups.next().is_some_and(|group| {
                group.len() == digits && group.bytes().all(|byte| byte.is_ascii_hexdigit())
            })
        }) && groups.next().is_none();
        if is_uuid {
            Ok(Self(meeting_id))
        } else {
            Err(MainViewIdError::MeetingId)
        }
    }
}

impl From<MeetingId> for String {
    fn from(meeting_id: MeetingId) -> Self {
        meeting_id.0
    }
}

/// One audio side of a call, as the main window names it.
// Core's `Stem` has no `specta` derive, so the bindings need this copy.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum StemSide {
    Local,
    Remote,
}

/// The call file the player opens: what the media link named.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(tag = "file", rename_all = "snake_case")]
pub enum PlayedMedia {
    /// `call.mp4`.
    Video,
    /// One stem file of one segment.
    Stem { segment: u32, side: StemSide },
    /// The call as a whole: the player picks its file.
    Folder,
}

impl From<MediaTarget> for PlayedMedia {
    fn from(target: MediaTarget) -> Self {
        match target {
            MediaTarget::Video => Self::Video,
            MediaTarget::Stem { number, stem } => Self::Stem {
                segment: number,
                side: match stem {
                    Stem::Local => StemSide::Local,
                    Stem::Remote => StemSide::Remote,
                },
            },
            MediaTarget::Folder => Self::Folder,
        }
    }
}
