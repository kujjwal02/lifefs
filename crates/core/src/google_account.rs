//! Google accounts (decision 109): any number of signed-in accounts, keyed by email. Each one has
//! its uses as switches, and one account, or none, keeps recordings.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use strum::{Display, EnumString, IntoStaticStr, VariantArray};

use crate::{ClosedSet, UnknownVariant};

/// What lifefs does with one Google account. Each use is a switch on the account.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[derive(JsonSchema, EnumString, IntoStaticStr, Display, VariantArray)]
#[strum(serialize_all = "snake_case")]
#[strum(parse_err_ty = UnknownVariant, parse_err_fn = UnknownVariant::of::<Self>)]
pub enum GoogleUse {
    /// The calendar source pulls the account's events, which name calls.
    Calendar,
    /// The player streams recordings the account holds in Drive.
    DrivePlayback,
}

impl ClosedSet for GoogleUse {
    const FIELD: &'static str = "google_use";
}

/// One use's switch.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[derive(JsonSchema, EnumString, IntoStaticStr, Display, VariantArray)]
#[strum(serialize_all = "snake_case")]
#[strum(parse_err_ty = UnknownVariant, parse_err_fn = UnknownVariant::of::<Self>)]
pub enum UseSwitch {
    On,
    Off,
}

impl ClosedSet for UseSwitch {
    const FIELD: &'static str = "use_switch";
}

/// Which stored secret holds a grant's refresh token. The store's
/// `google_account_grants.token_kind` holds `as_str`, which is the secret kind's name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[derive(JsonSchema, EnumString, IntoStaticStr, Display, VariantArray)]
#[strum(serialize_all = "snake_case")]
#[strum(parse_err_ty = UnknownVariant, parse_err_fn = UnknownVariant::of::<Self>)]
pub enum GrantToken {
    /// The account's own token, from a sign-in that asked every scope the account granted.
    #[strum(serialize = "google_refresh_token")]
    #[serde(rename = "google_refresh_token")]
    Account,
    /// A Drive-only token from the old split Drive sign-in. The next sign-in replaces it.
    #[strum(serialize = "drive_refresh_token")]
    #[serde(rename = "drive_refresh_token")]
    SplitDrive,
}

impl ClosedSet for GrantToken {
    const FIELD: &'static str = "grant_token";
}

/// Where a grant's scope list came from. The store's `google_account_grants.scopes_source` holds
/// `as_str`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[derive(JsonSchema, EnumString, IntoStaticStr, Display, VariantArray)]
#[strum(serialize_all = "snake_case")]
#[strum(parse_err_ty = UnknownVariant, parse_err_fn = UnknownVariant::of::<Self>)]
pub enum GrantScopes {
    /// Google's token reply listed them.
    GoogleReply,
    /// A migration or an import wrote what the token's sign-in most likely asked. The server's
    /// start asks Google once and stores the scopes its reply lists.
    Assumed,
}

impl ClosedSet for GrantScopes {
    const FIELD: &'static str = "grant_scopes";
}

/// Where a stored refresh token came from. The store's `secrets.token_origin` holds `as_str`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[derive(JsonSchema, EnumString, IntoStaticStr, Display, VariantArray)]
#[strum(serialize_all = "snake_case")]
#[strum(parse_err_ty = UnknownVariant, parse_err_fn = UnknownVariant::of::<Self>)]
pub enum TokenOrigin {
    /// `lifefs import mc` stored meeting-capture's own token: meeting-capture holds the same
    /// grant, so a revoke ends meeting-capture's access too.
    Imported,
    /// A lifefs sign-in, from the app or the CLI, stored it.
    SignedIn,
}

impl ClosedSet for TokenOrigin {
    const FIELD: &'static str = "token_origin";
}

/// A Google account's address. Google treats an address case-insensitively, so two spellings
/// of one address are equal, hash alike and name one account; the spelling first stored is kept
/// for display and for the subject of the account's sealed secrets. Parse it once where it
/// enters: a route path or body, a sign-in reply, a CLI flag.
#[derive(Debug, Clone, Serialize, JsonSchema)]
#[serde(transparent)]
pub struct GoogleEmail(String);

impl GoogleEmail {
    /// # Errors
    /// [`GoogleEmailError`] for text with no `@`, or with blanks around it.
    pub fn parse(text: &str) -> Result<Self, GoogleEmailError> {
        let is_address = text.contains('@') && text.trim() == text;
        if is_address {
            Ok(Self(text.to_owned()))
        } else {
            Err(GoogleEmailError {
                found: text.to_owned(),
            })
        }
    }

    /// The spelling as stored.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The form two spellings of one address share. Postgres's `lower()` gives the same form,
    /// and the store's unique index uses it.
    #[must_use]
    pub fn key(&self) -> String {
        self.0.to_lowercase()
    }

    /// Whether `text` is a spelling of this address.
    #[must_use]
    pub fn is_spelled(&self, text: &str) -> bool {
        self.key() == text.to_lowercase()
    }
}

impl PartialEq for GoogleEmail {
    fn eq(&self, other: &Self) -> bool {
        self.key() == other.key()
    }
}

impl Eq for GoogleEmail {}

impl std::hash::Hash for GoogleEmail {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.key().hash(state);
    }
}

impl std::fmt::Display for GoogleEmail {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl std::str::FromStr for GoogleEmail {
    type Err = GoogleEmailError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        Self::parse(text)
    }
}

impl<'de> Deserialize<'de> for GoogleEmail {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        Self::parse(&text).map_err(serde::de::Error::custom)
    }
}

/// Text that is no Google account address. Names the field.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("email {found:?} is not an email address: it needs an @ and no blanks around it")]
pub struct GoogleEmailError {
    pub found: String,
}

/// The copy of finished call media to Google Drive (decision 109): off, or on to the one account
/// whose Drive keeps new recordings. On always names its keeper, so a copy with nowhere to go
/// cannot be stored. A keeper change moves new copies only; each copy records its own account.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum DriveCopy {
    Off,
    On { keeper: GoogleEmail },
}
