//! The server config file: TOML, read once at start and validated once. Every error names the
//! field, and a closed field lists its valid options.
//!
//! ```toml
//! listen_addr = "127.0.0.1:7420"   # loopback only (decision 44)
//! database_url = "postgres://lifefs@127.0.0.1:5432/lifefs"
//! secrets_key_path = "/Users/me/.config/lifefs/secrets.key"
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
//! pg_bin_dir = "/opt/homebrew/opt/postgresql@17/bin"   # default: the tools on PATH
//! ```

use std::net::SocketAddr;
use std::path::{Path, PathBuf};

use lifefs_core::{CallLimits, IdleFloor};
use lifefs_settings::SecretKey;
use serde::Deserialize;

const MIN_POLL_INTERVAL_MS: u64 = 100;
const MAX_POLL_INTERVAL_MS: u64 = 60_000;
const DEFAULT_IDLE_SWEEP_INTERVAL_MS: u64 = 30_000;
const MIN_IDLE_SWEEP_INTERVAL_MS: u64 = 1_000;
const MAX_IDLE_SWEEP_INTERVAL_MS: u64 = 300_000;
const MAX_IDLE_TIMEOUT_MS: u32 = 3_600_000;

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ServerConfig {
    pub listen_addr: SocketAddr,
    pub database_url: DatabaseUrl,
    /// The 0600 key file that seals the secrets table (decision 28).
    pub secrets_key_path: PathBuf,
    pub logs: LogsConfig,
    pub worker: WorkerConfig,
    #[serde(default)]
    pub calls: CallsConfig,
    #[serde(default)]
    pub backups: BackupsConfig,
}

/// Where database backups go and where the Postgres tools are.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct BackupsConfig {
    /// The folder for dumps, mode 0700. `None` puts them in `backups` beside the secrets key.
    pub dir: Option<PathBuf>,
    /// The folder with `pg_dump`, `pg_restore`, `createdb` and `dropdb`. `None` finds them on
    /// `PATH`, which a server started by launchd may not have.
    pub pg_bin_dir: Option<PathBuf>,
}

/// The Postgres URL. `Debug` masks its password, so a logged or printed config leaks no secret.
#[derive(Clone, Deserialize)]
#[serde(transparent)]
pub struct DatabaseUrl(String);

impl DatabaseUrl {
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Debug for DatabaseUrl {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let Ok(mut url) = url::Url::parse(&self.0) else {
            // An unparsed URL may still hold a password, so none of it is shown.
            return formatter.write_str("DatabaseUrl(<not a URL>)");
        };
        if url.password().is_some() {
            // `set_password` fails only for URLs that cannot hold one, which this one does.
            let _masked = url.set_password(Some("***"));
        }
        write!(formatter, "DatabaseUrl({url})")
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "sink", rename_all = "snake_case", deny_unknown_fields)]
pub enum LogsConfig {
    Stderr,
    DailyFiles { dir: PathBuf },
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkerConfig {
    /// How long the worker sleeps when no job is due.
    pub poll_interval_ms: u64,
}

#[derive(Debug, Clone, Deserialize)]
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

    /// Reads and validates the file at `path`, then loads the secrets key it names.
    ///
    /// # Errors
    /// [`ConfigError`] naming the field that is missing, unknown or invalid.
    pub fn load(path: &Path) -> Result<(Self, SecretKey), ConfigError> {
        let text = std::fs::read_to_string(path).map_err(|source| ConfigError::Read {
            path: path.to_owned(),
            source,
        })?;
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
        // lifefs-settings owns the key file rules: 0600, a regular file, 32 bytes of base64.
        let secret_key =
            SecretKey::load(&config.secrets_key_path).map_err(|error| ConfigError::Invalid {
                field: "secrets_key_path",
                reason: error.to_string(),
            })?;
        Ok((config, secret_key))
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
        let database_url = self.database_url.as_str();
        if !(database_url.starts_with("postgres://") || database_url.starts_with("postgresql://")) {
            return Err(ConfigError::Invalid {
                field: "database_url",
                reason: "must start with postgres:// or postgresql://".to_owned(),
            });
        }
        if !self.secrets_key_path.is_absolute() {
            return Err(ConfigError::Invalid {
                field: "secrets_key_path",
                reason: "must be an absolute path".to_owned(),
            });
        }
        let backup_paths = [
            ("backups.dir", self.backups.dir.as_deref()),
            ("backups.pg_bin_dir", self.backups.pg_bin_dir.as_deref()),
        ];
        for (field, path) in backup_paths {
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
