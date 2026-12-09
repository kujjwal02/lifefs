//! The CLI's settings, read once from the environment at start.
//!
//! A few variables, so no config file: `DATABASE_URL` for the store commands, `LIFEFS_LOG_DIR`
//! for the log folder, `LIFEFS_CALLS_DIR` for the call folders, and `LIFEFS_SERVER_URL` with
//! `LIFEFS_TOKEN_FILE` for the commands that call the server. Each is checked by the command
//! that needs it, so a bad value fails that command only.

use std::net::IpAddr;
use std::path::PathBuf;

use url::{Host, Url};

/// Where the desktop app keeps its data in dev builds, as `just logs` reads it.
const APP_DATA_FOLDER: &str = "app.lifefs.dev.desktop";

pub(crate) struct CliConfig {
    /// The daily log files of every service.
    pub log_dir: PathBuf,
    /// The desktop app's folder of call folders, for the commands that read recorded media.
    pub calls_dir: PathBuf,
    pub database: DatabaseSetting,
    pub server: ServerSetting,
}

/// The server's default `listen_addr`.
const DEFAULT_SERVER_URL: &str = "http://127.0.0.1:7420";
pub(crate) const SERVER_URL_VARIABLE: &str = "LIFEFS_SERVER_URL";
pub(crate) const TOKEN_FILE_VARIABLE: &str = "LIFEFS_TOKEN_FILE";
/// Refused when set: it would hold token bytes, which every child process inherits.
const TOKEN_BYTES_VARIABLE: &str = "LIFEFS_TOKEN";
const CALLS_DIR_VARIABLE: &str = "LIFEFS_CALLS_DIR";

/// The variables `lifefs mcp` reads, as the environment had them at start.
pub(crate) struct ServerSetting {
    url: Option<String>,
    token_file: Option<PathBuf>,
    token_bytes: TokenBytesVariable,
}

enum TokenBytesVariable {
    Set,
    Unset,
}

/// Where the server commands send requests, and the file that holds their token.
pub(crate) struct ServerTarget {
    /// The server's base URL, always with a trailing slash so a relative join keeps its path.
    pub base: Url,
    /// The `/mcp` endpoint, for `lifefs mcp`.
    pub endpoint: Url,
    pub token_file: PathBuf,
}

/// Only the store commands need a database, so a missing URL fails there, not at start.
pub(crate) enum DatabaseSetting {
    Url(DatabaseUrl),
    Unset,
}

/// A `postgres://` URL. Never printed with its password.
pub(crate) struct DatabaseUrl(Url);

#[derive(Debug, thiserror::Error)]
pub(crate) enum ConfigError {
    #[error("{variable} is not set; {hint}")]
    Missing {
        variable: &'static str,
        hint: &'static str,
    },
    #[error("{variable} is not valid: {reason}")]
    Invalid {
        variable: &'static str,
        reason: String,
    },
}

impl CliConfig {
    /// # Errors
    ///
    /// [`ConfigError`] naming the variable that is not valid, or the home folder when it is
    /// unknown and `LIFEFS_LOG_DIR` is unset.
    pub(crate) fn from_env() -> Result<Self, ConfigError> {
        let log_dir = match std::env::var_os("LIFEFS_LOG_DIR") {
            Some(dir) => PathBuf::from(dir),
            None => app_data_dir("set it, or set LIFEFS_LOG_DIR")?.join("logs"),
        };
        let calls_dir = match std::env::var_os(CALLS_DIR_VARIABLE) {
            Some(dir) => PathBuf::from(dir),
            None => app_data_dir("set it, or set LIFEFS_CALLS_DIR")?.join("calls"),
        };
        let database = match std::env::var("DATABASE_URL") {
            Ok(text) => DatabaseSetting::Url(DatabaseUrl::parse(&text)?),
            Err(std::env::VarError::NotPresent) => DatabaseSetting::Unset,
            Err(std::env::VarError::NotUnicode(_)) => {
                return Err(ConfigError::Invalid {
                    variable: "DATABASE_URL",
                    reason: "it is not UTF-8".to_owned(),
                });
            }
        };
        let server = ServerSetting {
            url: std::env::var(SERVER_URL_VARIABLE).ok(),
            token_file: std::env::var_os(TOKEN_FILE_VARIABLE).map(PathBuf::from),
            token_bytes: if std::env::var_os(TOKEN_BYTES_VARIABLE).is_some() {
                TokenBytesVariable::Set
            } else {
                TokenBytesVariable::Unset
            },
        };
        Ok(Self {
            log_dir,
            calls_dir,
            database,
            server,
        })
    }

    /// The `/mcp` endpoint and the token file. A token goes over plain `http` only to a
    /// loopback host; any other host needs `https`.
    ///
    /// # Errors
    /// [`ConfigError`] naming the variable that is missing, set when it must not be, or not
    /// valid.
    pub(crate) fn require_server(&self) -> Result<ServerTarget, ConfigError> {
        match self.server.token_bytes {
            TokenBytesVariable::Unset => {}
            TokenBytesVariable::Set => {
                return Err(ConfigError::Invalid {
                    variable: TOKEN_BYTES_VARIABLE,
                    reason: format!("it must be unset; set {TOKEN_FILE_VARIABLE} to a token file"),
                });
            }
        }
        let token_file = self.server.token_file.clone().ok_or(ConfigError::Missing {
            variable: TOKEN_FILE_VARIABLE,
            hint: "set it to the path of a file that holds a token from `lifefs tokens issue`",
        })?;
        let invalid = |reason: String| ConfigError::Invalid {
            variable: SERVER_URL_VARIABLE,
            reason,
        };
        let mut base = Url::parse(self.server.url.as_deref().unwrap_or(DEFAULT_SERVER_URL))
            .map_err(|error| invalid(error.to_string()))?;
        match base.scheme() {
            "https" => {}
            "http" if is_loopback(base.host().as_ref()) => {}
            "http" => {
                return Err(invalid(
                    "plain http would send the token in the clear; use https, or a loopback host"
                        .to_owned(),
                ));
            }
            other => {
                return Err(invalid(format!(
                    "scheme is {other:?}; valid options: http (loopback only), https"
                )));
            }
        }
        // A relative join keeps a path prefix, such as a proxy's `/lifefs/`.
        if !base.path().ends_with('/') {
            let with_slash = format!("{}/", base.path());
            base.set_path(&with_slash);
        }
        let endpoint = base
            .join("mcp")
            .map_err(|error| invalid(error.to_string()))?;
        Ok(ServerTarget {
            base,
            endpoint,
            token_file,
        })
    }

    /// A panic dumps the flight recorder into a new folder here.
    pub(crate) fn panic_dump_dir(&self) -> PathBuf {
        self.log_dir.join("panics")
    }

    /// # Errors
    ///
    /// [`ConfigError::Missing`] when `DATABASE_URL` is unset.
    pub(crate) fn require_database(&self) -> Result<&DatabaseUrl, ConfigError> {
        match &self.database {
            DatabaseSetting::Url(url) => Ok(url),
            DatabaseSetting::Unset => Err(ConfigError::Missing {
                variable: "DATABASE_URL",
                hint: "set it to the server's postgres:// URL",
            }),
        }
    }
}

fn is_loopback(host: Option<&Host<&str>>) -> bool {
    match host {
        Some(Host::Domain(name)) => name.eq_ignore_ascii_case("localhost"),
        Some(Host::Ipv4(address)) => IpAddr::V4(*address).is_loopback(),
        Some(Host::Ipv6(address)) => IpAddr::V6(*address).is_loopback(),
        None => false,
    }
}

fn app_data_dir(hint: &'static str) -> Result<PathBuf, ConfigError> {
    let base = directories::BaseDirs::new().ok_or(ConfigError::Missing {
        variable: "HOME",
        hint,
    })?;
    Ok(base.data_dir().join(APP_DATA_FOLDER))
}

impl DatabaseUrl {
    fn parse(text: &str) -> Result<Self, ConfigError> {
        let invalid = |reason: String| ConfigError::Invalid {
            variable: "DATABASE_URL",
            reason,
        };
        let url = Url::parse(text).map_err(|error| invalid(error.to_string()))?;
        match url.scheme() {
            "postgres" | "postgresql" => {}
            other => {
                return Err(invalid(format!(
                    "scheme is {other:?}; valid options: postgres, postgresql"
                )));
            }
        }
        if url.path().trim_start_matches('/').is_empty() {
            return Err(invalid("it names no database".to_owned()));
        }
        Ok(Self(url))
    }

    pub(crate) fn as_str(&self) -> &str {
        self.0.as_str()
    }
}

impl std::fmt::Debug for DatabaseUrl {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut shown = self.0.clone();
        if shown.password().is_some() {
            // `set_password` fails only for URLs that cannot have a password at all.
            shown
                .set_password(Some("redacted"))
                .map_err(|()| std::fmt::Error)?;
        }
        formatter.write_str(shown.as_str())
    }
}
