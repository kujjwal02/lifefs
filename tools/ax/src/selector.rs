//! The app a command reads, where a walk starts in it, and what it looks for.

use std::path::PathBuf;

/// The app to read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AppTarget {
    /// By bundle id, such as `com.tinyspeck.slackmacgap`.
    Bundle(String),
    /// By the absolute path of its binary. The dev desktop app runs as a bare binary, which
    /// macOS lists with no bundle id.
    Executable(PathBuf),
}

impl AppTarget {
    /// # Errors
    /// The text names no target; the error lists the valid forms.
    pub fn parse(text: &str) -> Result<Self, String> {
        let invalid = || {
            format!("--app must be bundle:<bundle id> or executable:<absolute path>, got '{text}'")
        };
        if let Some(bundle_id) = text.strip_prefix("bundle:") {
            return if bundle_id.is_empty() {
                Err(invalid())
            } else {
                Ok(Self::Bundle(bundle_id.to_owned()))
            };
        }
        let path = PathBuf::from(text.strip_prefix("executable:").ok_or_else(invalid)?);
        if path.is_absolute() {
            Ok(Self::Executable(path))
        } else {
            Err(invalid())
        }
    }
}

impl std::fmt::Display for AppTarget {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Bundle(bundle_id) => write!(formatter, "bundle:{bundle_id}"),
            Self::Executable(path) => write!(formatter, "executable:{}", path.display()),
        }
    }
}

/// The element a walk starts from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Root {
    MainWindow,
    FocusedWindow,
    /// Every window of the app, in the app's order.
    AnyWindow,
    /// The app's menu bar extras: its status items and their open menus.
    MenuExtras,
    /// The first window whose title starts with the text.
    WindowTitle(String),
}

impl Root {
    /// # Errors
    /// The text names no root; the error lists the valid ones.
    pub fn parse(text: &str) -> Result<Self, String> {
        match text {
            "main-window" => Ok(Self::MainWindow),
            "focused-window" => Ok(Self::FocusedWindow),
            "any-window" => Ok(Self::AnyWindow),
            "menu-extras" => Ok(Self::MenuExtras),
            other => other
                .strip_prefix("title:")
                .filter(|prefix| !prefix.is_empty())
                .map(|prefix| Self::WindowTitle(prefix.to_owned()))
                .ok_or_else(|| {
                    format!(
                        "--root must be main-window, focused-window, any-window, menu-extras or \
                         title:<prefix>, got '{other}'"
                    )
                }),
        }
    }
}

/// Which text attribute a match reads. The match types serve the macOS walk only.
#[cfg(target_os = "macos")]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextField {
    DomId,
    Description,
    Title,
}

#[cfg(target_os = "macos")]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextRule {
    Exact,
    Prefix,
}

#[cfg(target_os = "macos")]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextMatch {
    pub field: TextField,
    pub rule: TextRule,
    pub text: String,
}

#[cfg(target_os = "macos")]
impl TextMatch {
    #[must_use]
    pub fn holds(&self, found: Option<&str>) -> bool {
        found.is_some_and(|found| match self.rule {
            TextRule::Exact => found == self.text,
            TextRule::Prefix => found.starts_with(&self.text),
        })
    }
}

/// A control the walk looks for: every part given must hold.
#[cfg(target_os = "macos")]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Selector {
    pub role: Option<String>,
    pub text: Option<TextMatch>,
}
