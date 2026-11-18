//! The cloned mc data folder: where its inputs and its job store live. The oracle only reads it.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

/// mc's bundle id, which names its data folder on every platform.
const MC_DATA_FOLDER: &str = "com.ujjwalkumar.meetingcapture";

#[derive(Debug, thiserror::Error)]
pub enum CloneError {
    #[error("mc data clone {path} cannot be read: {source}")]
    Unreadable {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error(
        "{path} is mc's live data folder. Clone it first: cp -c -R \"<MC data>\" <scratch>/mc-data"
    )]
    LiveFolder { path: PathBuf },
    #[error("{path} holds no jobs.sqlite, so it is not a clone of mc's data folder")]
    NoJobStore { path: PathBuf },
}

/// The stored input kinds mc parses a transcript from and lifefs imports. mc's third kind is
/// skipped legacy input (decision 41): the oracle neither lists its files nor reads its rows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, serde::Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum InputKind {
    BrowserCallLog,
    SlackHuddleLog,
}

impl InputKind {
    const ALL: [InputKind; 2] = [InputKind::BrowserCallLog, InputKind::SlackHuddleLog];

    /// The kind of a stored `input_kind` value, or `None` for skipped legacy input.
    pub fn from_stored(text: &str) -> Option<Self> {
        match text {
            "browser-call-log" => Some(InputKind::BrowserCallLog),
            "slack-huddle-log" => Some(InputKind::SlackHuddleLog),
            _ => None,
        }
    }

    /// The data-folder subfolder mc saves this kind in.
    fn folder(self) -> &'static str {
        match self {
            InputKind::BrowserCallLog => "browser-calls",
            InputKind::SlackHuddleLog => "huddles",
        }
    }

    /// Browser-call folders also hold `.rejoin` markers, which are not inputs.
    fn extension(self) -> &'static str {
        match self {
            InputKind::BrowserCallLog | InputKind::SlackHuddleLog => "jsonl",
        }
    }
}

/// One stored input, by its path relative to the data folder.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct StoredInput {
    pub kind: InputKind,
    pub relative_path: PathBuf,
}

/// A read-only APFS clone of mc's data folder.
pub struct McClone {
    root: PathBuf,
}

impl McClone {
    /// Accepts a folder that holds `jobs.sqlite` and is not mc's live data folder.
    pub fn open(path: &Path) -> Result<Self, CloneError> {
        let root = path
            .canonicalize()
            .map_err(|source| CloneError::Unreadable {
                path: path.to_path_buf(),
                source,
            })?;
        let live_folder = directories::BaseDirs::new()
            .map(|dirs| dirs.data_dir().join(MC_DATA_FOLDER))
            .and_then(|live| live.canonicalize().ok());
        if live_folder.is_some_and(|live| root.starts_with(live)) {
            return Err(CloneError::LiveFolder { path: root });
        }
        if !root.join("jobs.sqlite").is_file() {
            return Err(CloneError::NoJobStore { path: root });
        }
        Ok(Self { root })
    }

    pub fn job_store_path(&self) -> PathBuf {
        self.root.join("jobs.sqlite")
    }

    pub fn absolute(&self, input: &StoredInput) -> PathBuf {
        self.root.join(&input.relative_path)
    }

    /// Every stored input of every kind, sorted by kind and path.
    pub fn inputs(&self) -> Result<Vec<StoredInput>, CloneError> {
        let mut inputs = Vec::new();
        for kind in InputKind::ALL {
            let folder = self.root.join(kind.folder());
            let entries = std::fs::read_dir(&folder).map_err(|source| CloneError::Unreadable {
                path: folder.clone(),
                source,
            })?;
            for entry in entries {
                let entry = entry.map_err(|source| CloneError::Unreadable {
                    path: folder.clone(),
                    source,
                })?;
                let path = entry.path();
                if path.extension() == Some(OsStr::new(kind.extension())) {
                    inputs.push(StoredInput {
                        kind,
                        relative_path: Path::new(kind.folder()).join(entry.file_name()),
                    });
                }
            }
        }
        inputs.sort();
        Ok(inputs)
    }
}

/// The part of a stored `input_path` below mc's data folder. Rows hold absolute paths on the Mac
/// that wrote them, so the clone's own location does not matter.
pub fn relative_to_data_folder(input_path: &Path) -> Option<PathBuf> {
    let mut components = input_path.components();
    components.find(|component| component.as_os_str() == MC_DATA_FOLDER)?;
    let relative: PathBuf = components.collect();
    (!relative.as_os_str().is_empty()).then_some(relative)
}
