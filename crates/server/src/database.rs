//! The Postgres the server uses: one someone else runs, or the desktop app's own, which the
//! server starts before it connects and stops after it stops serving.

use std::path::PathBuf;

use lifefs_embedded_postgres::{PgvectorFiles, PostgresError, PostgresFolders, RunningPostgres};

use lifefs_server_config::{DatabaseConfig, DatabaseUrl};

pub enum ServerDatabase {
    External { url: DatabaseUrl },
    Embedded(Box<RunningPostgres>),
}

impl ServerDatabase {
    /// Starts an embedded database. An external one is only named here; the store connects.
    ///
    /// # Errors
    /// `PostgresError` when the embedded database does not start.
    pub async fn start(config: &DatabaseConfig) -> Result<Self, PostgresError> {
        match config {
            DatabaseConfig::External { url } => Ok(Self::External { url: url.clone() }),
            DatabaseConfig::Embedded {
                data_dir,
                install_dir,
                pgvector_library,
                pgvector_sql_dir,
            } => {
                let folders = PostgresFolders {
                    data_dir: data_dir.clone(),
                    install_dir: install_dir.clone(),
                    pgvector: PgvectorFiles {
                        library: pgvector_library.clone(),
                        sql_dir: pgvector_sql_dir.clone(),
                    },
                };
                lifefs_embedded_postgres::start(&folders)
                    .await
                    .map(|postgres| Self::Embedded(Box::new(postgres)))
            }
        }
    }

    #[must_use]
    pub fn url(&self) -> &str {
        match self {
            Self::External { url } => url.as_str(),
            Self::Embedded(postgres) => postgres.url(),
        }
    }

    /// The embedded database's tool folder. An external database's tools are the config's.
    #[must_use]
    pub fn pg_bin_dir(&self) -> Option<PathBuf> {
        match self {
            Self::External { .. } => None,
            Self::Embedded(postgres) => Some(postgres.bin_dir()),
        }
    }

    /// Stops an embedded database. A failed stop is logged; the server exits anyway.
    pub async fn stop(self) {
        match self {
            Self::External { .. } => {}
            Self::Embedded(postgres) => {
                if let Err(error) = (*postgres).stop().await {
                    tracing::error!(
                        error.kind = "postgres.stop_failed",
                        exception.message = %error,
                        "the embedded database did not stop"
                    );
                }
            }
        }
    }
}
