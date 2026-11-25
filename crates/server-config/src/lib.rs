//! The server config file: TOML, read once at start and validated once. Every error names the
//! field, and a closed field lists its valid options. The desktop app writes its own server's
//! file through the same type, so a field the server renames fails the app's build.
//!
//! ```toml
//! listen_addr = "127.0.0.1:7420"   # loopback only (decision 44)
//! secrets_key_path = "/Users/me/.config/lifefs/secrets.key"
//! missing_secrets_key = "refuse"   # or "create", for the desktop app's own server
//! token_dir = "/Users/me/Library/Application Support/app.lifefs.desktop/server"   # optional
//!
//! [database]
//! kind = "external"
//! url = "postgres://lifefs@127.0.0.1:5432/lifefs"
//!
//! # or the desktop app's own Postgres, which the server starts and stops itself:
//! # kind = "embedded"
//! # data_dir = ".../server/postgres/data"
//! # install_dir = ".../server/postgres/install"
//! # pgvector_library = "/Applications/lifefs.app/Contents/Frameworks/vector.dylib"
//! # pgvector_sql_dir = "/Applications/lifefs.app/Contents/Resources/pgvector"
//!
//! [logs]
//! sink = "daily_files"          # or "stderr"
//! dir = "/Users/me/Library/Logs/lifefs"
//!
//! [worker]
//! poll_interval_ms = 2000
//!
//! [calls]                       # optional
//! idle_sweep_interval_ms = 30000
//! idle_timeout_ms = 300000      # must be greater than idle_sweep_interval_ms, and 180000 or more
//! idle_floor = "heartbeats"     # or "drill_override", for a drill under 180000
//!
//! [backups]                     # optional
//! dir = "/Users/me/.config/lifefs/backups"   # default: `backups` beside the secrets key
//! pg_bin_dir = "/opt/homebrew/opt/postgresql@17/bin"   # default: the embedded database's
//!                                                      # tools, or the tools on PATH
//! ```

use std::net::SocketAddr;
use std::path::{Path, PathBuf};

use lifefs_core::{CallLimits, IdleFloor};
use lifefs_settings::SecretKey;
use serde::{Deserialize, Serialize};

mod database;
pub use database::{DatabaseConfig, DatabaseUrl};

const MIN_POLL_INTERVAL_MS: u64 = 100;
/// The top-level key that named the database before the `[database]` table.
const OLD_DATABASE_URL_KEY: &str = "database_url";
/// initdb writes this file into a data folder it set up.
const POSTGRES_VERSION_FILE: &str = "PG_VERSION";
const MAX_POLL_INTERVAL_MS: u64 = 60_000;
const DEFAULT_IDLE_SWEEP_INTERVAL_MS: u64 = 30_000;
const MIN_IDLE_SWEEP_INTERVAL_MS: u64 = 1_000;
const MAX_IDLE_SWEEP_INTERVAL_MS: u64 = 300_000;
const MAX_IDLE_TIMEOUT_MS: u32 = 3_600_000;

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ServerConfig {
    pub listen_addr: SocketAddr,
    pub database: DatabaseConfig,
    /// The 0600 key file that seals the secrets table (decision 28).
    pub secrets_key_path: PathBuf,
    #[serde(default)]
    pub missing_secrets_key: MissingSecretsKey,
    /// The folder of the desktop app's two token files. When set, the server issues a missing
    /// or unknown token there after its migrations and before it listens. The app has no CLI step.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token_dir: Option<PathBuf>,
    pub logs: LogsConfig,
    pub worker: WorkerConfig,
    #[serde(default)]
    pub calls: CallsConfig,
    #[serde(default)]
    pub backups: BackupsConfig,
}

/// Where database backups go and where the Postgres tools are.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct BackupsConfig {
    /// The folder for dumps, mode 0700. `None` puts them in `backups` beside the secrets key.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dir: Option<PathBuf>,
    /// The folder with `pg_dump`, `pg_restore`, `createdb` and `dropdb`. `None` takes the
    /// embedded database's tools, or with an external database finds them on `PATH`, which a
    /// server started by launchd may not have.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pg_bin_dir: Option<PathBuf>,
}

/// Where the secrets key `load_for_serve` returns came from, so the server can log a new one once
/// its logs are open.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SecretsKeyOrigin {
    Loaded,
    Created,
}

/// What the server does when the secrets key file is missing.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MissingSecretsKey {
    /// Stop with an error: a new key cannot open secrets sealed with the old one.
    #[default]
    Refuse,
    /// Create one, for the desktop app's own server on its first start.
    Create,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(tag = "sink", rename_all = "snake_case", deny_unknown_fields)]
pub enum LogsConfig {
    Stderr,
    DailyFiles { dir: PathBuf },
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct WorkerConfig {
    /// How long the worker sleeps when no job is due.
    pub poll_interval_ms: u64,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct CallsConfig {
    /// How often the sweeper looks for idle calls. An idle end lands up to this late.
    pub idle_sweep_interval_ms: u64,
    /// How long a call gets no line, with its intake open, before it ends `idle`. The rejoin
    /// window is twice this.
    pub idle_timeout_ms: u32,
    /// Whether `idle_timeout_ms` must be at least three heartbeats. Only a drill sets the override.
    pub idle_floor: IdleFloor,
}

impl CallsConfig {
    /// The limits `core::call::step` applies.
    #[must_use]
    pub fn limits(&self) -> CallLimits {
        CallLimits::from_idle_timeout_ms(self.idle_timeout_ms)
    }
}

impl Default for CallsConfig {
    fn default() -> Self {
        Self {
            idle_sweep_interval_ms: DEFAULT_IDLE_SWEEP_INTERVAL_MS,
            idle_timeout_ms: CallLimits::DEFAULT_IDLE_TIMEOUT_MS,
            idle_floor: IdleFloor::Heartbeats,
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("cannot read the config file {path}: {source}")]
    Read {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("config field `{field}`: {reason}")]
    Parse { field: String, reason: String },
    #[error("config field `{field}`: {reason}")]
    Invalid { field: &'static str, reason: String },
    #[error("cannot write the config: {reason}")]
    Write { reason: String },
}

impl ServerConfig {
    /// The folder for dumps: the configured one, or `backups` beside the secrets key file.
    #[must_use]
    pub fn backup_dir(&self) -> PathBuf {
        self.backups.dir.clone().unwrap_or_else(|| {
            self.secrets_key_path
                .parent()
                .map_or_else(|| "backups".into(), |folder| folder.join("backups"))
        })
    }

    /// Reads and validates the file at `path`, then loads the secrets key it names. Writes nothing.
    ///
    /// # Errors
    /// [`ConfigError`] naming the field that is missing, unknown or invalid.
    pub fn load(path: &Path) -> Result<(Self, SecretKey), ConfigError> {
        let config = Self::parse(path)?;
        let secret_key = config.load_secrets_key()?;
        Ok((config, secret_key))
    }

    /// As [`Self::load`], for `serve`: with `missing_secrets_key = "create"`, a missing key of a
    /// fresh embedded database is written first.
    ///
    /// # Errors
    /// [`ConfigError`] naming the field that is missing, unknown or invalid.
    pub fn load_for_serve(path: &Path) -> Result<(Self, SecretKey, SecretsKeyOrigin), ConfigError> {
        let config = Self::parse(path)?;
        let origin = config.create_missing_secrets_key()?;
        let secret_key = config.load_secrets_key()?;
        Ok((config, secret_key, origin))
    }

    /// The file's text, for a program that writes the config, after the same checks a read
    /// makes.
    ///
    /// # Errors
    /// [`ConfigError`] naming the invalid field, or saying why the text cannot be written.
    pub fn file_text(&self) -> Result<String, ConfigError> {
        self.validate()?;
        toml::to_string(self).map_err(|error| ConfigError::Write {
            reason: error.to_string(),
        })
    }

    fn parse(path: &Path) -> Result<Self, ConfigError> {
        let text = std::fs::read_to_string(path).map_err(|source| ConfigError::Read {
            path: path.to_owned(),
            source,
        })?;
        refuse_top_level_database_url(&text)?;
        let config: Self = serde_path_to_error::deserialize(
            toml::Deserializer::parse(&text).map_err(|error| ConfigError::Parse {
                field: "(file)".to_owned(),
                reason: error.message().to_owned(),
            })?,
        )
        .map_err(|error| ConfigError::Parse {
            field: error.path().to_string(),
            reason: error.inner().message().to_owned(),
        })?;
        config.validate()?;
        Ok(config)
    }

    fn load_secrets_key(&self) -> Result<SecretKey, ConfigError> {
        // lifefs-settings owns the key file rules: 0600, a regular file, 32 bytes of base64.
        SecretKey::load(&self.secrets_key_path).map_err(|error| ConfigError::Invalid {
            field: "secrets_key_path",
            reason: error.to_string(),
        })
    }

    /// With `missing_secrets_key = "create"`, writes a key when the file is missing and the
    /// embedded database is not set up yet, through the same code as `lifefs secrets init-key`.
    /// A database that is set up may hold secrets sealed with the lost key, so then the start
    /// stops. Its folder is made owner-only when missing.
    fn create_missing_secrets_key(&self) -> Result<SecretsKeyOrigin, ConfigError> {
        let path = &self.secrets_key_path;
        let data_dir = match (self.missing_secrets_key, &self.database) {
            // `validate` refuses "create" with an external database.
            (MissingSecretsKey::Refuse, _)
            | (MissingSecretsKey::Create, DatabaseConfig::External { .. }) => {
                return Ok(SecretsKeyOrigin::Loaded);
            }
            (MissingSecretsKey::Create, _) if path.exists() => return Ok(SecretsKeyOrigin::Loaded),
            (MissingSecretsKey::Create, DatabaseConfig::Embedded { data_dir, .. }) => data_dir,
        };
        let invalid = |reason: String| ConfigError::Invalid {
            field: "secrets_key_path",
            reason,
        };
        if data_dir.join(POSTGRES_VERSION_FILE).exists() {
            return Err(invalid(format!(
                "the key file is missing, and the database in {} may hold secrets sealed with \
                 it; restore the key file",
                data_dir.display()
            )));
        }
        if let Some(folder) = path.parent() {
            use std::os::unix::fs::DirBuilderExt as _;
            std::fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(folder)
                .map_err(|error| invalid(format!("cannot create its folder: {error}")))?;
        }
        SecretKey::create_file(path).map_err(|error| invalid(error.to_string()))?;
        Ok(SecretsKeyOrigin::Created)
    }

    fn validate(&self) -> Result<(), ConfigError> {
        // Plain HTTP carries bearer tokens and observation content, so only this host may
        // connect (decision 44).
        if !self.listen_addr.ip().is_loopback() {
            return Err(ConfigError::Invalid {
                field: "listen_addr",
                reason: format!(
                    "{} is not a loopback address; use 127.0.0.1 or [::1] and reach the server \
                     over an SSH tunnel (decision 44)",
                    self.listen_addr.ip()
                ),
            });
        }
        self.database.validate()?;
        match (self.missing_secrets_key, &self.database) {
            (MissingSecretsKey::Create, DatabaseConfig::External { .. }) => {
                return Err(ConfigError::Invalid {
                    field: "missing_secrets_key",
                    reason: "\"create\" is for an embedded database only; valid options with an \
                             external one: \"refuse\""
                        .to_owned(),
                });
            }
            (MissingSecretsKey::Refuse, _)
            | (MissingSecretsKey::Create, DatabaseConfig::Embedded { .. }) => {}
        }
        let optional_paths = [
            ("secrets_key_path", Some(self.secrets_key_path.as_path())),
            ("token_dir", self.token_dir.as_deref()),
            ("backups.dir", self.backups.dir.as_deref()),
            ("backups.pg_bin_dir", self.backups.pg_bin_dir.as_deref()),
        ];
        for (field, path) in optional_paths {
            if path.is_some_and(|path| !path.is_absolute()) {
                return Err(ConfigError::Invalid {
                    field,
                    reason: "must be an absolute path".to_owned(),
                });
            }
        }
        match &self.logs {
            LogsConfig::Stderr => {}
            LogsConfig::DailyFiles { dir } => {
                if !dir.is_absolute() {
                    return Err(ConfigError::Invalid {
                        field: "logs.dir",
                        reason: "must be an absolute path".to_owned(),
                    });
                }
            }
        }
        let interval_ms = self.worker.poll_interval_ms;
        if !(MIN_POLL_INTERVAL_MS..=MAX_POLL_INTERVAL_MS).contains(&interval_ms) {
            return Err(ConfigError::Invalid {
                field: "worker.poll_interval_ms",
                reason: format!("must be {MIN_POLL_INTERVAL_MS} to {MAX_POLL_INTERVAL_MS}"),
            });
        }
        self.calls.validate()
    }
}

impl CallsConfig {
    fn validate(&self) -> Result<(), ConfigError> {
        let sweep_ms = self.idle_sweep_interval_ms;
        if !(MIN_IDLE_SWEEP_INTERVAL_MS..=MAX_IDLE_SWEEP_INTERVAL_MS).contains(&sweep_ms) {
            return Err(ConfigError::Invalid {
                field: "calls.idle_sweep_interval_ms",
                reason: format!(
                    "must be {MIN_IDLE_SWEEP_INTERVAL_MS} to {MAX_IDLE_SWEEP_INTERVAL_MS}"
                ),
            });
        }
        let timeout_ms = self.idle_timeout_ms;
        if u64::from(timeout_ms) <= sweep_ms {
            return Err(ConfigError::Invalid {
                field: "calls.idle_timeout_ms",
                reason: format!(
                    "must be greater than calls.idle_sweep_interval_ms, got {timeout_ms} and {sweep_ms}"
                ),
            });
        }
        if let Err(below) = CallLimits::check_idle_timeout_ms(timeout_ms, self.idle_floor) {
            return Err(ConfigError::Invalid {
                field: "calls.idle_timeout_ms",
                reason: below.to_string(),
            });
        }
        if timeout_ms > MAX_IDLE_TIMEOUT_MS {
            return Err(ConfigError::Invalid {
                field: "calls.idle_timeout_ms",
                reason: format!("must be at most {MAX_IDLE_TIMEOUT_MS}"),
            });
        }
        Ok(())
    }
}

/// A config written before the `[database]` table names its Postgres in a top-level
/// `database_url`. The error says how to move it. A file that does not parse is left to the
/// deserializer, which names the place.
fn refuse_top_level_database_url(text: &str) -> Result<(), ConfigError> {
    let has_old_key = text
        .parse::<toml::Table>()
        .is_ok_and(|table| table.contains_key(OLD_DATABASE_URL_KEY));
    if has_old_key {
        return Err(ConfigError::Invalid {
            field: OLD_DATABASE_URL_KEY,
            reason: "the database now has its own table: replace `database_url = \"...\"` with \
                     `[database]`, `kind = \"external\"` and `url = \"...\"` at the end of the file"
                .to_owned(),
        });
    }
    Ok(())
}
