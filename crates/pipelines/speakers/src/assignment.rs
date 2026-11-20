//! Who a speaker is: the closed assignment and the three `speakers` columns that store it.

use lifefs_core::speaker::{SpeakerIdentity, SpeakerIdentityEvent};
use uuid::Uuid;

use crate::SpeakersError;
use crate::people::PersonId;

/// Who a speaker is, with the value each identity carries. `Debug` prints a suggested name's
/// length only.
#[derive(Clone, PartialEq, Eq)]
pub enum SpeakerAssignment {
    Unassigned,
    /// A stored voice is close, but not close enough to label.
    SuggestedPerson {
        person_id: PersonId,
    },
    /// The name agent read a name from the transcript. No person is tied yet.
    SuggestedName {
        name: String,
    },
    /// The owner's decision.
    Confirmed {
        person_id: PersonId,
    },
    /// The owner's decision.
    MarkedUnknown,
}

/// What the `person_id` and `suggested_name` columns of a row hold.
enum NamedBy {
    Nobody,
    Person(PersonId),
    Name(String),
    PersonAndName,
}

impl SpeakerAssignment {
    #[must_use]
    pub(crate) const fn identity(&self) -> SpeakerIdentity {
        match self {
            Self::Unassigned => SpeakerIdentity::Unassigned,
            Self::SuggestedPerson { .. } | Self::SuggestedName { .. } => SpeakerIdentity::Suggested,
            Self::Confirmed { .. } => SpeakerIdentity::Confirmed,
            Self::MarkedUnknown => SpeakerIdentity::MarkedUnknown,
        }
    }

    /// The lifecycle event that writing this assignment is.
    pub(crate) const fn event(&self) -> SpeakerIdentityEvent {
        match self {
            Self::Unassigned => SpeakerIdentityEvent::MatchWithdrawn,
            Self::SuggestedPerson { .. } => SpeakerIdentityEvent::VoiceSuggested,
            Self::SuggestedName { .. } => SpeakerIdentityEvent::NameSuggested,
            Self::Confirmed { .. } => SpeakerIdentityEvent::OwnerConfirmed,
            Self::MarkedUnknown => SpeakerIdentityEvent::OwnerMarkedUnknown,
        }
    }

    pub(crate) const fn person_id(&self) -> Option<Uuid> {
        match self {
            Self::SuggestedPerson { person_id } | Self::Confirmed { person_id } => {
                Some(person_id.0)
            }
            Self::Unassigned | Self::SuggestedName { .. } | Self::MarkedUnknown => None,
        }
    }

    pub(crate) fn suggested_name(&self) -> Option<&str> {
        match self {
            Self::SuggestedName { name } => Some(name),
            Self::Unassigned
            | Self::SuggestedPerson { .. }
            | Self::Confirmed { .. }
            | Self::MarkedUnknown => None,
        }
    }

    /// Reads the three columns back. A shape the CHECK forbids is a stored-value error. The
    /// identity text parses into the closed set, so a value outside it is one too.
    pub(crate) fn from_columns(
        identity: &str,
        person_id: Option<Uuid>,
        suggested_name: Option<String>,
    ) -> Result<Self, SpeakersError> {
        let identity = identity
            .parse::<SpeakerIdentity>()
            .map_err(|unknown| SpeakersError::Stored(unknown.to_string()))?;
        let named_by = match (person_id, suggested_name) {
            (None, None) => NamedBy::Nobody,
            (Some(id), None) => NamedBy::Person(PersonId(id)),
            (None, Some(name)) => NamedBy::Name(name),
            (Some(_), Some(_)) => NamedBy::PersonAndName,
        };
        match (identity, named_by) {
            (SpeakerIdentity::Unassigned, NamedBy::Nobody) => Ok(Self::Unassigned),
            (SpeakerIdentity::Suggested, NamedBy::Person(person_id)) => {
                Ok(Self::SuggestedPerson { person_id })
            }
            (SpeakerIdentity::Suggested, NamedBy::Name(name)) => Ok(Self::SuggestedName { name }),
            (SpeakerIdentity::Confirmed, NamedBy::Person(person_id)) => {
                Ok(Self::Confirmed { person_id })
            }
            (SpeakerIdentity::MarkedUnknown, NamedBy::Nobody) => Ok(Self::MarkedUnknown),
            (
                SpeakerIdentity::Unassigned | SpeakerIdentity::MarkedUnknown,
                NamedBy::Person(_) | NamedBy::Name(_) | NamedBy::PersonAndName,
            )
            | (SpeakerIdentity::Suggested, NamedBy::Nobody | NamedBy::PersonAndName)
            | (
                SpeakerIdentity::Confirmed,
                NamedBy::Nobody | NamedBy::Name(_) | NamedBy::PersonAndName,
            ) => Err(SpeakersError::Stored(
                "speaker columns disagree with identity".into(),
            )),
        }
    }
}

// Hand-written so a `?assignment` in a log never prints a suggested name.
impl std::fmt::Debug for SpeakerAssignment {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unassigned => formatter.write_str("Unassigned"),
            Self::SuggestedPerson { person_id } => formatter
                .debug_struct("SuggestedPerson")
                .field("person_id", person_id)
                .finish(),
            Self::SuggestedName { name } => formatter
                .debug_struct("SuggestedName")
                .field("name_chars", &name.chars().count())
                .finish(),
            Self::Confirmed { person_id } => formatter
                .debug_struct("Confirmed")
                .field("person_id", person_id)
                .finish(),
            Self::MarkedUnknown => formatter.write_str("MarkedUnknown"),
        }
    }
}
