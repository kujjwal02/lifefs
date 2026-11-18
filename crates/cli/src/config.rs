//! The CLI's settings, read once from the environment at start.
//!
//! Two variables, so no config file: `DATABASE_URL` for the store commands and `LIFEFS_LOG_DIR`
//! for the log folder.

use std::path::PathBuf;

use url::Url;

/// Where the desktop app keeps its data in dev builds, as `just logs` reads it.
const APP_DATA_FOLDER: &str = "app.lifefs.dev.desktop";

pub(crate) struct CliConfig {
    /// The daily log files of every service.
    pub log_dir: PathBuf,
    pub database: DatabaseSetting,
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
            None => default_log_dir()?,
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
        Ok(Self { log_dir, database })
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

fn default_log_dir() -> Result<PathBuf, ConfigError> {
    let base = directories::BaseDirs::new().ok_or(ConfigError::Missing {
        variable: "HOME",
        hint: "set it, or set LIFEFS_LOG_DIR",
    })?;
    Ok(base.data_dir().join(APP_DATA_FOLDER).join("logs"))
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
