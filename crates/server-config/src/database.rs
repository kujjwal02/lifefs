//! The `[database]` table: a Postgres someone else runs, or the desktop app's own.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use super::ConfigError;

/// Which Postgres the server uses.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum DatabaseConfig {
    /// A Postgres someone else runs: `just dev`, the VM, a hosted server.
    External { url: DatabaseUrl },
    /// The desktop app's own Postgres. The server starts it before it connects and stops it
    /// after it stops serving.
    Embedded {
        data_dir: PathBuf,
        install_dir: PathBuf,
        /// The app's `vector.dylib`.
        pgvector_library: PathBuf,
        /// The folder with `vector.control` and the `vector--*.sql` scripts.
        pgvector_sql_dir: PathBuf,
    },
}

/// The Postgres URL. `Debug` masks its password, so a logged or printed config leaks no secret.
#[derive(Clone, Deserialize, Serialize)]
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

impl DatabaseConfig {
    pub(super) fn validate(&self) -> Result<(), ConfigError> {
        match self {
            Self::External { url } => {
                let url = url.as_str();
                if url.starts_with("postgres://") || url.starts_with("postgresql://") {
                    Ok(())
                } else {
                    Err(ConfigError::Invalid {
                        field: "database.url",
                        reason: "must start with postgres:// or postgresql://".to_owned(),
                    })
                }
            }
            Self::Embedded {
                data_dir,
                install_dir,
                pgvector_library,
                pgvector_sql_dir,
            } => {
                let paths = [
                    ("database.data_dir", data_dir),
                    ("database.install_dir", install_dir),
                    ("database.pgvector_library", pgvector_library),
                    ("database.pgvector_sql_dir", pgvector_sql_dir),
                ];
                match paths.into_iter().find(|(_, path)| !path.is_absolute()) {
                    Some((field, _)) => Err(ConfigError::Invalid {
                        field,
                        reason: "must be an absolute path".to_owned(),
                    }),
                    None => Ok(()),
                }
            }
        }
    }
}
