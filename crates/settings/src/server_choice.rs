//! Which server this Mac's app talks to: its own, which it starts and stops, or a remote one the
//! user named. The tokens of a remote server live in files of the app, never in this file.
//! `LIFEFS_SERVER_URL` overrides the choice for a launch from a shell.

use serde::{Deserialize, Serialize};
use url::Url;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum ServerChoice {
    #[default]
    Local,
    Remote {
        url: RemoteServerUrl,
    },
}

/// A server address a bearer token may go to: https, or http to this Mac only, so the token never
/// crosses a network in clear text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct RemoteServerUrl(Url);

/// Why a text is not a `RemoteServerUrl`. The texts name no field; the caller adds it.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum RemoteUrlProblem {
    #[error("is not a URL: {0}")]
    NotUrl(String),
    #[error(
        "must use https for a host other than this Mac (127.0.0.1, ::1 or localhost); the device token would cross the network in clear text"
    )]
    PlainHttpToNetwork,
    #[error("has scheme {0:?}; valid options: https, or http to 127.0.0.1, ::1 or localhost")]
    Scheme(String),
    #[error("must not hold {0}; valid form: scheme://host[:port]")]
    ExtraPart(ExtraUrlPart),
}

/// A part of a URL that a server address does not carry. A password in the URL would reach
/// `settings.json` and the job host's arguments; a path would send the two clients to different
/// routes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExtraUrlPart {
    Userinfo,
    Path,
    Query,
    Fragment,
}

impl std::fmt::Display for ExtraUrlPart {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::Userinfo => "a user name or password",
            Self::Path => "a path",
            Self::Query => "a query",
            Self::Fragment => "a fragment",
        })
    }
}

impl RemoteServerUrl {
    /// # Errors
    ///
    /// The `RemoteUrlProblem` that rules the text out.
    pub fn parse(text: &str) -> Result<Self, RemoteUrlProblem> {
        let url =
            Url::parse(text.trim()).map_err(|error| RemoteUrlProblem::NotUrl(error.to_string()))?;
        let extra_part = if !url.username().is_empty() || url.password().is_some() {
            Some(ExtraUrlPart::Userinfo)
        } else if url.path() != "/" {
            Some(ExtraUrlPart::Path)
        } else if url.query().is_some() {
            Some(ExtraUrlPart::Query)
        } else if url.fragment().is_some() {
            Some(ExtraUrlPart::Fragment)
        } else {
            None
        };
        if let Some(part) = extra_part {
            return Err(RemoteUrlProblem::ExtraPart(part));
        }
        match url.scheme() {
            "https" => Ok(Self(url)),
            "http" if is_this_mac(&url) => Ok(Self(url)),
            "http" => Err(RemoteUrlProblem::PlainHttpToNetwork),
            other => Err(RemoteUrlProblem::Scheme(other.to_owned())),
        }
    }

    #[must_use]
    pub const fn as_url(&self) -> &Url {
        &self.0
    }
}

/// Whether `url` names this Mac: `localhost` or a loopback address. The one rule for where a
/// bearer token or an API key may travel in clear text.
#[must_use]
pub(crate) fn is_this_mac(url: &Url) -> bool {
    match url.host() {
        Some(url::Host::Domain(domain)) => domain == "localhost",
        Some(url::Host::Ipv4(address)) => address.is_loopback(),
        Some(url::Host::Ipv6(address)) => address.is_loopback(),
        None => false,
    }
}

impl TryFrom<String> for RemoteServerUrl {
    type Error = RemoteUrlProblem;

    fn try_from(text: String) -> Result<Self, Self::Error> {
        Self::parse(&text)
    }
}

impl From<RemoteServerUrl> for String {
    fn from(url: RemoteServerUrl) -> Self {
        url.0.into()
    }
}
