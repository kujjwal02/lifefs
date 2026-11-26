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

/// The account whose Drive keeps new recordings. Changing it moves new copies only.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum RecordingsKeeper {
    Account(String),
    NoAccount,
}
