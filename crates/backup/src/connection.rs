//! Where the tools connect. Each tool gets the configured URL as `--dbname=<url>` with the
//! password removed, so query options (`sslmode`, `host=` socket folders) and IPv6 hosts reach
//! libpq unchanged. The password goes into a 0600 `PGPASSFILE` in a private 0700 folder for one
//! operation, so it is in no argument list and no error text, and the tools run without
//! `DATABASE_URL` in their environment.

use std::fs::Permissions;
use std::io::Write as _;
use std::os::unix::fs::{OpenOptionsExt as _, PermissionsExt as _};
use std::path::{Path, PathBuf};
use std::str::FromStr as _;

use percent_encoding::percent_decode_str;
use sqlx::postgres::PgConnectOptions;
use url::Url;

use crate::scratch::{SCRATCH_PREFIX, ScratchDatabase};

/// Query parameters that would point a tool at another database than the URL path names.
/// Restoring into the scratch database depends on the path being the only database name.
const DATABASE_OVERRIDES: [&str; 2] = ["dbname", "service"];

/// Why the configured database URL cannot be used. Never holds the URL.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum DatabaseUrlError {
    #[error("database_url is not a URL")]
    NotUrl,
    #[error("database_url must use the postgres or postgresql scheme")]
    NotPostgres,
    #[error("database_url must name a database in its path")]
    NoDatabase,
    #[error(
        "database_url must not set dbname or service in its query; name the database in the path"
    )]
    DatabaseOverride,
    #[error("database_url must not set sslpassword; the tools would see it in their arguments")]
    SslPassword,
    #[error("database_url password or database is not valid percent-encoded UTF-8")]
    NotUtf8,
    #[error("database_url password must not hold a line break")]
    PasswordLineBreak,
    #[error("database_url must not name a database that starts with the scratch prefix")]
    ScratchPrefix,
}

/// The configured database, split into the URL the tools get and the password they read from a
/// file.
#[derive(Clone)]
pub(crate) struct PgTarget {
    /// The configured URL without its password.
    url: Url,
    password: Option<String>,
    database: String,
}

fn decoded(text: &str) -> Result<String, DatabaseUrlError> {
    percent_decode_str(text)
        .decode_utf8()
        .map(std::borrow::Cow::into_owned)
        .map_err(|_| DatabaseUrlError::NotUtf8)
}

/// Takes the password out of the URL, from its user part or a `password` query parameter.
/// The other query pieces stay as written: re-encoding them would turn `%20` into `+`, which
/// libpq does not decode.
fn without_password(mut url: Url) -> Result<(Url, Option<String>), DatabaseUrlError> {
    let mut password = url.password().map(decoded).transpose()?;
    url.set_password(None)
        .map_err(|()| DatabaseUrlError::NotUrl)?;
    let query = url.query().unwrap_or_default().to_owned();
    let mut kept = Vec::new();
    for piece in query.split('&').filter(|piece| !piece.is_empty()) {
        let (key, value) = piece.split_once('=').unwrap_or((piece, ""));
        if decoded(key)? == "password" {
            password = Some(decoded(value)?);
        } else {
            kept.push(piece);
        }
    }
    let kept = kept.join("&");
    url.set_query((!kept.is_empty()).then_some(kept.as_str()));
    Ok((url, password))
}

impl PgTarget {
    pub(crate) fn parse(database_url: &str) -> Result<Self, DatabaseUrlError> {
        let url = Url::parse(database_url).map_err(|_| DatabaseUrlError::NotUrl)?;
        if !matches!(url.scheme(), "postgres" | "postgresql") {
            return Err(DatabaseUrlError::NotPostgres);
        }
        if url
            .query_pairs()
            .any(|(key, _)| DATABASE_OVERRIDES.contains(&key.as_ref()))
        {
            return Err(DatabaseUrlError::DatabaseOverride);
        }
        if url.query_pairs().any(|(key, _)| key == "sslpassword") {
            return Err(DatabaseUrlError::SslPassword);
        }
        let database = decoded(url.path().trim_start_matches('/'))?;
        if database.is_empty() || database.contains('/') {
            return Err(DatabaseUrlError::NoDatabase);
        }
        // A live database with a scratch-like name would sit one check away from `dropdb`.
        if database.starts_with(SCRATCH_PREFIX) {
            return Err(DatabaseUrlError::ScratchPrefix);
        }
        let (url, password) = without_password(url)?;
        if password
            .as_deref()
            .is_some_and(|password| password.contains(['\n', '\r']))
        {
            return Err(DatabaseUrlError::PasswordLineBreak);
        }
        Ok(Self {
            url,
            password,
            database,
        })
    }

    pub(crate) fn database(&self) -> &str {
        &self.database
    }

    /// `--dbname=` for the live database: what `pg_dump` reads and where `createdb` and
    /// `dropdb` connect to run their statement.
    pub(crate) fn live_dbname_arg(&self) -> String {
        format!("--dbname={}", self.url)
    }

    pub(crate) fn maintenance_db_arg(&self) -> String {
        format!("--maintenance-db={}", self.url)
    }

    /// `--dbname=` for a scratch database: the configured URL with only the path changed.
    pub(crate) fn scratch_dbname_arg(&self, scratch: &ScratchDatabase) -> String {
        format!("--dbname={}", self.scratch_url(scratch))
    }

    fn scratch_url(&self, scratch: &ScratchDatabase) -> Url {
        let mut url = self.url.clone();
        url.set_path(&format!("/{}", scratch.as_str()));
        url
    }

    /// In-process connection options, with the password, for the live or a scratch database.
    pub(crate) fn connect_options(
        &self,
        scratch: Option<&ScratchDatabase>,
    ) -> Result<PgConnectOptions, sqlx::Error> {
        let url = scratch.map_or_else(|| self.url.clone(), |scratch| self.scratch_url(scratch));
        let options = PgConnectOptions::from_str(url.as_str())?;
        Ok(match &self.password {
            Some(password) => options.password(password),
            None => options,
        })
    }

    /// The password file for one operation, or `None` when the URL has no password.
    pub(crate) fn password_file(&self) -> Result<Option<PasswordFile>, std::io::Error> {
        self.password
            .as_deref()
            .map(PasswordFile::write)
            .transpose()
    }
}

/// A `PGPASSFILE` in its own 0700 folder. Dropping it removes the folder.
pub(crate) struct PasswordFile {
    // Held for its Drop, which removes the folder and the file.
    _folder: tempfile::TempDir,
    file: PathBuf,
}

impl PasswordFile {
    fn write(password: &str) -> Result<Self, std::io::Error> {
        let folder = tempfile::Builder::new()
            .prefix("lifefs-backup-")
            .tempdir()?;
        std::fs::set_permissions(folder.path(), Permissions::from_mode(0o700))?;
        let file = folder.path().join("pgpass");
        let mut writer = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&file)?;
        // Every host, port, database and user field is a wildcard, so the one line also covers
        // the scratch database. libpq reads `\` and `:` escaped.
        let escaped = password.replace('\\', "\\\\").replace(':', "\\:");
        writeln!(writer, "*:*:*:*:{escaped}")?;
        Ok(Self {
            _folder: folder,
            file,
        })
    }

    pub(crate) fn path(&self) -> &Path {
        &self.file
    }
}
