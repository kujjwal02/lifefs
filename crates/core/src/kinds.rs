//! Closed sets that more than one crate compares: sources, token scopes, pipeline steps, and the
//! pipeline version a derived record or failure carries.

use schemars::JsonSchema;
use serde::{Deserialize, Deserializer, Serialize};
use strum::{Display, EnumString, IntoStaticStr, VariantArray};

use crate::{ClosedSet, JobState, UnknownVariant};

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
    /// Ask the model whether the captions make sense (decision 122). It runs beside the chain,
    /// before the echo pass of the same revision.
    CaptionCheck,
}

impl ClosedSet for JobKind {
    const FIELD: &'static str = "job_kind";
}

impl JobKind {
    /// The kind whose end queues this one, and the states of that kind that do (decision 122).
    /// The step that ends queues the next kind, and the chain repair finds a kind missing after
    /// its predecessor ended, from this one rule. The echo pass and the render start on a
    /// failed predecessor too: a caption check or an extraction that ran out of retries must not
    /// cost the call its echo judgement or its note (decision 18).
    #[must_use]
    pub const fn starts_after(self) -> Option<(Self, &'static [JobState])> {
        match self {
            Self::Transcribe => None,
            Self::MatchCalendar | Self::CaptionCheck => {
                Some((Self::Transcribe, &[JobState::Succeeded]))
            }
            Self::EchoPass => Some((Self::CaptionCheck, &[JobState::Succeeded, JobState::Failed])),
            Self::Extract => Some((Self::MatchCalendar, &[JobState::Succeeded])),
            Self::RenderNote => Some((Self::Extract, &[JobState::Succeeded, JobState::Failed])),
        }
    }

    /// The kinds that `done` ending in `state` starts, by [`Self::starts_after`], for a meeting
    /// that holds `held`. Two steps go ahead of this rule, each beside its call: a caption
    /// verdict that changes the merge starts no echo pass, since the new revision's transcribe
    /// starts its own checks; and a failed extraction queues the render at once, so a partial
    /// note is written while it retries (decision 18).
    pub fn started_by(done: Self, state: JobState, held: ChainScope) -> impl Iterator<Item = Self> {
        Self::VARIANTS.iter().copied().filter(move |next| {
            next.starts_after()
                .is_some_and(|(step, states)| step == done && states.contains(&state))
                && held.covers(next.scope())
        })
    }

    /// The meetings this kind runs for. The caption check and the echo pass read the merge
    /// with call audio, so a meeting with none never needs them.
    #[must_use]
    pub const fn scope(self) -> ChainScope {
        match self {
            Self::CaptionCheck | Self::EchoPass => ChainScope::MergedCallAudio,
            Self::Transcribe | Self::MatchCalendar | Self::Extract | Self::RenderNote => {
                ChainScope::EveryMeeting
            }
        }
    }
}

/// The meetings a job kind runs for, and what a meeting's revision holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChainScope {
    EveryMeeting,
    /// The revisions whose transcript merged call audio. The echo pass judges mic lines, which
    /// only call audio brings, and a transcript from before the echo pass, such as an mc
    /// import's, records no audio, so its missing echo job is no broken chain.
    MergedCallAudio,
}

impl ChainScope {
    /// Whether a revision that holds `self` holds what a kind of scope `needed` reads.
    #[must_use]
    pub(crate) const fn covers(self, needed: Self) -> bool {
        match (self, needed) {
            (Self::MergedCallAudio, Self::EveryMeeting | Self::MergedCallAudio)
            | (Self::EveryMeeting, Self::EveryMeeting) => true,
            (Self::EveryMeeting, Self::MergedCallAudio) => false,
        }
    }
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
