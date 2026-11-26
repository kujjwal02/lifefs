//! Closed sets that more than one crate compares: sources, token scopes, pipeline steps, and the
//! pipeline version a derived record or failure carries.

use schemars::JsonSchema;
use serde::{Deserialize, Deserializer, Serialize};
use strum::{Display, EnumString, IntoStaticStr, VariantArray};

use crate::{ClosedSet, UnknownVariant};

/// Where an observation came from. A new source adds one variant here and one `#source`
/// element in the architecture model.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
#[derive(JsonSchema, EnumString, IntoStaticStr, Display, VariantArray)]
#[strum(serialize_all = "kebab-case")]
#[strum(parse_err_ty = UnknownVariant, parse_err_fn = UnknownVariant::of::<Self>)]
pub enum SourceKind {
    /// Meet captions, chat and roster lines from the Chrome extension.
    Meet,
    /// Slack huddle caption lines read from the huddle window.
    SlackHuddle,
    /// Google Calendar events, stored as observations so a calendar match is rebuildable.
    GoogleCalendar,
    /// Facts meeting-capture computed and lifefs cannot recompute, such as the calendar event
    /// as it was at match time. Written once by `lifefs import mc`.
    McLegacy,
    /// Capture times and speech-to-text windows of a call's recorded stems, from the desktop.
    /// It never opens a call: a line joins the call Meet or the huddle reader opened.
    CallAudio,
}

impl ClosedSet for SourceKind {
    const FIELD: &'static str = "source_kind";
}

impl SourceKind {
    /// Whether the module that keeps the source's accounts adds and removes its connections. A
    /// pull then never adds one, so a pull that ran while the owner removed the account stores
    /// nothing. Other sources add their connection at the first pull or event.
    #[must_use]
    pub const fn has_account_kept_connections(self) -> bool {
        match self {
            Self::GoogleCalendar => true,
            Self::Meet | Self::SlackHuddle | Self::McLegacy | Self::CallAudio => false,
        }
    }
}

/// What an API token may do (decision 29).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[derive(JsonSchema, EnumString, IntoStaticStr, Display, VariantArray)]
#[strum(serialize_all = "snake_case")]
#[strum(parse_err_ty = UnknownVariant, parse_err_fn = UnknownVariant::of::<Self>)]
pub enum TokenScope {
    /// Upload observations from a device.
    Device,
    /// Everything the CLI does.
    Admin,
    /// Read lifefs data through the MCP server.
    AgentRead,
    /// Read, and start or stop agent runs.
    AgentControl,
    /// The desktop's main window: the library, people, speakers and Ask, writes included
    /// (decision 68). It holds no device and uploads nothing.
    MainWindow,
}

impl ClosedSet for TokenScope {
    const FIELD: &'static str = "token_scope";
}

/// One pipeline step a meeting goes through. Each is its own job row (decision 24), in the
/// order of meeting-capture's `Step`: captured, transcribed, matched, extracted, written.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[derive(JsonSchema, EnumString, IntoStaticStr, Display, VariantArray)]
#[strum(serialize_all = "snake_case")]
#[strum(parse_err_ty = UnknownVariant, parse_err_fn = UnknownVariant::of::<Self>)]
pub enum JobKind {
    /// Settle the transcript: the captions, or speech-to-text of the call's stems.
    Transcribe,
    /// Match the meeting to a stored calendar event.
    MatchCalendar,
    /// Extract notes with citations through the agent runner.
    Extract,
    /// Render the note and write it to the vault.
    RenderNote,
    /// Judge which mic lines of the merge repeat remote speech (decision 90). It runs beside the
    /// chain on the transcribe step's revision, so no step waits for it.
    EchoPass,
}

impl ClosedSet for JobKind {
    const FIELD: &'static str = "job_kind";
}

/// The version of the code that made a derived record or a failure. A deploy that raises it
/// queues every `NeedsCodeFix` job from another version again (decision 18).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, JsonSchema)]
#[serde(transparent)]
pub struct PipelineVersion(String);

/// A pipeline version text that breaks the format rule.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error(
    "pipeline_version {found:?} is not valid: use 1 to {MAX_PIPELINE_VERSION_LEN} characters \
     from a-z, 0-9, '.', '-' and '+'"
)]
pub struct InvalidPipelineVersion {
    pub found: String,
}

const MAX_PIPELINE_VERSION_LEN: usize = 64;

impl PipelineVersion {
    /// The version every imported meeting-capture record and failure carries (decision 26).
    pub const MC_LEGACY: &'static str = "mc-0.14.0";

    /// # Errors
    /// Returns [`InvalidPipelineVersion`] for an empty or over-long text, or one with a
    /// character outside a-z, 0-9, '.', '-' and '+'.
    pub fn parse(text: &str) -> Result<Self, InvalidPipelineVersion> {
        let is_allowed = |character: char| {
            character.is_ascii_lowercase()
                || character.is_ascii_digit()
                || matches!(character, '.' | '-' | '+')
        };
        if text.is_empty() || text.len() > MAX_PIPELINE_VERSION_LEN || !text.chars().all(is_allowed)
        {
            return Err(InvalidPipelineVersion {
                found: text.to_owned(),
            });
        }
        Ok(Self(text.to_owned()))
    }

    /// `mc-0.14.0`.
    #[must_use]
    pub fn mc_legacy() -> Self {
        Self(Self::MC_LEGACY.to_owned())
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for PipelineVersion {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl<'de> Deserialize<'de> for PipelineVersion {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        Self::parse(&text).map_err(serde::de::Error::custom)
    }
}
