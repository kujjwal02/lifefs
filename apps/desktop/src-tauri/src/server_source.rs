//! Which server the app talks to, chosen once at launch: a server named in `LIFEFS_SERVER_URL`,
//! else the choice in the per-Mac settings: a remote server with its tokens in the app's `remote-servers` folder, or
//! the app's own `lifefs-server`, which `server_keeper` starts with the app and stops at quit.

use std::env::VarError;
use std::io::Write as _;
use std::net::{Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};

use lifefs_server_config::{
    BackupsConfig, CallsConfig, DatabaseConfig, LogsConfig, MissingSecretsKey, ServerConfig,
    WorkerConfig,
};
use lifefs_settings::ServerChoice;
use url::Url;

use crate::app_dirs::AppDirs;
use crate::server::{
    SERVER_URL_VARIABLE, ServerAddress, TokenStore, external_token_dir, external_url,
};

/// The app's own server port. A dev build has its own, so it can run beside the installed app.
pub const OWN_SERVER_PORT: u16 = if cfg!(debug_assertions) { 7421 } else { 7420 };
const CONFIG_FILE_NAME: &str = "server.toml";
/// How long the server's worker sleeps when no job is due.
const WORKER_POLL_INTERVAL_MS: u64 = 2000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ServerSource {
    External(ExternalServer),
    Own(OwnServer),
}

/// A server the app does not run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExternalServer {
    pub address: ServerAddress,
    pub named_by: ExternalNamer,
}

/// What named a server the app does not run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExternalNamer {
    /// `LIFEFS_SERVER_URL`, with the tokens in `LIFEFS_TOKEN_DIR` or `~/.config/lifefs`.
    Environment,
    /// The server choice in Settings, with the tokens in the app's `remote-servers` folder.
    Settings,
}

/// The app's own server: its folder, which holds its config, secrets key, both tokens and its
/// Postgres, and the port it listens on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OwnServer {
    pub address: ServerAddress,
    pub folder: PathBuf,
    pub port: u16,
}

impl ServerSource {
    /// `LIFEFS_SERVER_URL` wins over `choice`, so a launch from a shell can name another server.
    ///
    /// # Errors
    ///
    /// When `LIFEFS_SERVER_URL` is not a usable URL, or not Unicode.
    pub fn choose(dirs: &AppDirs, choice: &ServerChoice) -> anyhow::Result<Self> {
        match (std::env::var(SERVER_URL_VARIABLE), choice) {
            (Ok(text), _) => Ok(Self::External(ExternalServer {
                address: ServerAddress {
                    base_url: external_url(&text)?,
                    tokens: TokenStore::Folder(external_token_dir()),
                },
                named_by: ExternalNamer::Environment,
            })),
            (Err(VarError::NotUnicode(_)), _) => {
                anyhow::bail!("{SERVER_URL_VARIABLE} is not Unicode")
            }
            (Err(VarError::NotPresent), ServerChoice::Remote { url }) => {
                Ok(Self::External(ExternalServer {
                    address: ServerAddress {
                        base_url: url.as_url().clone(),
                        tokens: TokenStore::Folder(Some(dirs.remote_server(url))),
                    },
                    named_by: ExternalNamer::Settings,
                }))
            }
            (Err(VarError::NotPresent), ServerChoice::Local) => {
                let folder = dirs.server();
                let base_url = Url::parse(&format!("http://127.0.0.1:{OWN_SERVER_PORT}"))?;
                Ok(Self::Own(OwnServer {
                    address: ServerAddress {
                        base_url,
                        tokens: TokenStore::Folder(Some(folder.clone())),
                    },
                    folder,
                    port: OWN_SERVER_PORT,
                }))
            }
        }
    }

    #[must_use]
    pub const fn address(&self) -> &ServerAddress {
        match self {
            Self::External(external) => &external.address,
            Self::Own(own) => &own.address,
        }
    }
}

/// The server the app talks to, for the Settings Advanced pane. Paths are whole, so a copied
/// command works from any folder.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, specta::Type)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ServerInUse {
    /// The app's own server, started with the app.
    Own {
        base_url: String,
        folder: String,
        secrets_key_path: String,
    },
    /// The remote server chosen in Settings. Its secrets key lives with that server, so the app
    /// does not know its path.
    Remote { base_url: String },
    /// The server in `LIFEFS_SERVER_URL`, set in the shell that started the app.
    Environment { base_url: String, variable: String },
}

impl ServerSource {
    #[must_use]
    pub fn in_use(&self) -> ServerInUse {
        let base_url = self
            .address()
            .base_url
            .as_str()
            .trim_end_matches('/')
            .to_owned();
        match self {
            Self::External(external) => match external.named_by {
                ExternalNamer::Settings => ServerInUse::Remote { base_url },
                ExternalNamer::Environment => ServerInUse::Environment {
                    base_url,
                    variable: SERVER_URL_VARIABLE.to_owned(),
                },
            },
            Self::Own(own) => ServerInUse::Own {
                base_url,
                folder: own.folder.display().to_string(),
                secrets_key_path: own.secrets_key_path().display().to_string(),
            },
        }
    }
}

/// Which machine the server runs on, for the files it reads from the user's home folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServerMachine {
    /// The app's own server, or one at a loopback address, such as the owner's live server: it
    /// runs as this Mac's user and reads this Mac's files.
    ThisMac,
    /// A server at another host, which reads the files of its own machine.
    Other,
}

impl ServerSource {
    #[must_use]
    pub fn machine(&self) -> ServerMachine {
        match self {
            Self::Own(_) => ServerMachine::ThisMac,
            Self::External(external) => match external.address.base_url.host() {
                Some(url::Host::Domain(name)) if name.eq_ignore_ascii_case("localhost") => {
                    ServerMachine::ThisMac
                }
                Some(url::Host::Ipv4(ip)) if ip.is_loopback() => ServerMachine::ThisMac,
                Some(url::Host::Ipv6(ip)) if ip.is_loopback() => ServerMachine::ThisMac,
                Some(_) | None => ServerMachine::Other,
            },
        }
    }
}

/// The files of pgvector that the bundle ships for the server's Postgres.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PgvectorFiles {
    pub library: PathBuf,
    pub sql_dir: PathBuf,
}

impl OwnServer {
    #[must_use]
    pub fn secrets_key_path(&self) -> PathBuf {
        self.folder.join("secrets.key")
    }

    /// Writes the server's config for this launch, in an owner-only folder, and returns its path.
    /// The file is written whole each launch, so a new app version brings its own settings.
    ///
    /// # Errors
    ///
    /// When the folder or the file cannot be written.
    pub fn write_config(&self, logs: &Path, pgvector: &PgvectorFiles) -> std::io::Result<PathBuf> {
        owner_only_folder(&self.folder)?;
        let postgres = self.folder.join("postgres");
        let config = ServerConfig {
            listen_addr: SocketAddr::from((Ipv4Addr::LOCALHOST, self.port)),
            database: DatabaseConfig::Embedded {
                data_dir: postgres.join("data"),
                install_dir: postgres.join("install"),
                pgvector_library: pgvector.library.clone(),
                pgvector_sql_dir: pgvector.sql_dir.clone(),
            },
            secrets_key_path: self.secrets_key_path(),
            missing_secrets_key: MissingSecretsKey::Create,
            token_dir: Some(self.folder.clone()),
            logs: LogsConfig::DailyFiles {
                dir: logs.to_path_buf(),
            },
            worker: WorkerConfig {
                poll_interval_ms: WORKER_POLL_INTERVAL_MS,
            },
            calls: CallsConfig::default(),
            backups: BackupsConfig::default(),
        };
        let text = config.file_text().map_err(std::io::Error::other)?;
        let path = self.folder.join(CONFIG_FILE_NAME);
        // A temporary file renamed over the old one, so a crash never leaves half a config.
        let mut staged = tempfile::NamedTempFile::new_in(&self.folder)?;
        staged.write_all(text.as_bytes())?;
        staged.as_file().sync_all()?;
        staged.persist(&path).map_err(|failed| failed.error)?;
        Ok(path)
    }
}

fn owner_only_folder(folder: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::{DirBuilderExt as _, PermissionsExt as _};
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(folder)?;
    // A folder made before, by hand or by an older version, is made owner-only too.
    std::fs::set_permissions(folder, std::fs::Permissions::from_mode(0o700))
}
