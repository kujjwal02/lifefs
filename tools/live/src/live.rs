//! `Live`: everything a scenario touches during a run. The kit opens it on a fresh database,
//! hands it to the scenario, and closes it whatever the scenario did.

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::process::Stdio;
use std::time::Duration;

use anyhow::{Context as _, bail};
use lifefs_core::TokenScope;
use lifefs_store::{MintedToken, NewToken, Store};
use reqwest::Method;
use serde_json::Value;
use sqlx::postgres::{PgPoolOptions, PgRow};
use sqlx::{PgPool, Row as _};
use tokio::process::Command;
use tokio::sync::Mutex;

use crate::evidence::ServerLog;
use crate::link::{LinkState, PostgresLink};
use crate::narrate::say;
use crate::postgres::RunDatabase;
use crate::server::{Server, Timers};

const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
const CLI_LIMIT: Duration = Duration::from_secs(120);

/// The device token the kit issued. `Debug` hides it, and the kit never prints it.
struct DeviceToken(String);

impl std::fmt::Debug for DeviceToken {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("DeviceToken(..)")
    }
}

/// An HTTP answer. Status 0 means the request never got an answer; `body` then holds the error.
pub struct Reply {
    pub status: u16,
    pub body: Vec<u8>,
}

impl Reply {
    /// # Errors
    /// The body is not JSON.
    pub fn json(&self) -> anyhow::Result<Value> {
        serde_json::from_slice(&self.body)
            .with_context(|| format!("HTTP {} body is not JSON", self.status))
    }
}

pub struct CliOutcome {
    pub exit_code: Option<i32>,
    pub stdout: String,
}

pub struct Live {
    run_dir: PathBuf,
    bin_dir: PathBuf,
    database_url: String,
    store: Store,
    pool: PgPool,
    link: PostgresLink,
    server: Mutex<Option<Server>>,
    token: DeviceToken,
    http: reqwest::Client,
    failed_checks: std::sync::Mutex<Vec<String>>,
}

impl Live {
    /// Connects to the run's database and issues a device token. No server runs until
    /// [`Live::serve`].
    ///
    /// # Errors
    /// The database did not answer, or the run folder could not be made.
    pub async fn open(
        run_dir: PathBuf,
        bin_dir: PathBuf,
        database: &RunDatabase,
        postgres: std::net::SocketAddr,
    ) -> anyhow::Result<Self> {
        std::fs::create_dir_all(&run_dir)?;
        let store = Store::connect(&database.url).await?;
        let pool = PgPoolOptions::new()
            .max_connections(2)
            .connect(&database.url)
            .await?;
        let minted = MintedToken::mint()?;
        store
            .issue_token(&NewToken {
                scopes: BTreeSet::from([TokenScope::Device]),
                label: "live-run".to_owned(),
                secret_hash: minted.hash,
            })
            .await?;
        let link = PostgresLink::open(postgres).await?;
        Ok(Self {
            database_url: database.url.clone(),
            store,
            pool,
            link,
            server: Mutex::new(None),
            token: DeviceToken(minted.text),
            http: reqwest::Client::builder()
                .timeout(REQUEST_TIMEOUT)
                .build()?,
            failed_checks: std::sync::Mutex::new(Vec::new()),
            run_dir,
            bin_dir,
        })
    }

    /// Makes the server run on `timers`: starts it, or restarts it when it runs on other
    /// timers. It reaches Postgres through the link; the kit's own queries do not.
    ///
    /// # Errors
    /// The server did not start.
    pub async fn serve(&self, timers: Timers) -> anyhow::Result<()> {
        let mut running = self.server.lock().await;
        if let Some(server) = running.as_mut() {
            if server.timers() == timers {
                return Ok(());
            }
            say(format!("restarting the server on {timers:?}"));
            server.stop().await;
        }
        let secrets_key = self.run_dir.join("secrets.key");
        if !secrets_key.exists() {
            lifefs_settings::SecretKey::create_file(&secrets_key)?;
        }
        let mut linked_url = url::Url::parse(&self.database_url)?;
        linked_url
            .set_port(Some(self.link.port()))
            .map_err(|()| anyhow::anyhow!("the database URL cannot take a port"))?;
        let server = Server::start(
            self.bin_dir.join("lifefs-server"),
            &self.run_dir,
            linked_url.as_str(),
            &secrets_key,
            timers,
        )
        .await?;
        say(format!(
            "server ready at {} on {timers:?}",
            server.base_url()
        ));
        *running = Some(server);
        Ok(())
    }

    /// Kills the server with SIGKILL. The next [`Live::serve`] starts a new one on the same
    /// database and log folder.
    ///
    /// # Errors
    /// No server runs.
    pub async fn crash_server(&self) -> anyhow::Result<()> {
        let mut server = self.server.lock().await.take().context("no server runs")?;
        server.kill().await;
        say("server killed with SIGKILL".to_owned());
        Ok(())
    }

    /// The folder of the built binaries, the kit's own included.
    #[must_use]
    pub fn bin_dir(&self) -> &std::path::Path {
        &self.bin_dir
    }

    /// The run's folder, for files a scenario makes of its own.
    #[must_use]
    pub fn run_dir(&self) -> &std::path::Path {
        &self.run_dir
    }

    /// The run's database, reached directly.
    #[must_use]
    pub fn database_url(&self) -> &str {
        &self.database_url
    }

    /// The store on the run's database, for drivers that act as a client or the worker.
    #[must_use]
    pub fn store(&self) -> &Store {
        &self.store
    }

    #[must_use]
    pub fn notes_dir(&self) -> PathBuf {
        self.run_dir.join("notes")
    }

    /// Records a named expectation and prints `ok` or `FAIL`. A failed check fails the run.
    pub fn check(&self, label: &str, holds: bool) {
        if holds {
            say(format!("ok: {label}"));
        } else {
            say(format!("FAIL: {label}"));
            if let Ok(mut failed) = self.failed_checks.lock() {
                failed.push(label.to_owned());
            }
        }
    }

    /// Calls the server with the device token.
    ///
    /// # Errors
    /// The plan started no server.
    pub async fn api(
        &self,
        method: Method,
        path: &str,
        body: Option<&Value>,
    ) -> anyhow::Result<Reply> {
        let base_url = match self.server.lock().await.as_ref() {
            Some(server) => server.base_url().to_owned(),
            None => bail!("this scenario's plan starts no server"),
        };
        let mut request = self
            .http
            .request(method, format!("{base_url}{path}"))
            .bearer_auth(&self.token.0);
        if let Some(body) = body {
            request = request.json(body);
        }
        Ok(match request.send().await {
            Ok(response) => Reply {
                status: response.status().as_u16(),
                body: response.bytes().await?.to_vec(),
            },
            Err(error) => Reply {
                status: 0,
                body: error.to_string().into_bytes(),
            },
        })
    }

    /// Runs a query on the run's database, straight to Postgres, and gives each row as its
    /// columns joined by spaces. Every column must be text: cast with `::text`.
    ///
    /// # Errors
    /// The query failed, or a column is not text.
    pub async fn rows(&self, query: &'static str, binds: &[&str]) -> anyhow::Result<Vec<String>> {
        let mut statement = sqlx::query(query);
        for bind in binds {
            statement = statement.bind(*bind);
        }
        let mut lines = Vec::new();
        for row in statement.fetch_all(&self.pool).await? {
            let mut columns = Vec::with_capacity(row.len());
            for index in 0..row.len() {
                let column: Option<String> = row
                    .try_get(index)
                    .context("a column is not text; cast it with ::text")?;
                columns.push(column.unwrap_or_else(|| "-".to_owned()));
            }
            lines.push(columns.join(" "));
        }
        Ok(lines)
    }

    /// Runs a query on the run's database, straight to Postgres, and reads each row as `Row` by
    /// column name. The query is checked at run time: the kit's queries are not in the offline
    /// `.sqlx` cache, which only a live database regenerates.
    ///
    /// # Errors
    /// The query failed, or a column does not decode into its `Row` field.
    pub async fn rows_as<Row>(
        &self,
        query: &'static str,
        binds: &[&str],
    ) -> anyhow::Result<Vec<Row>>
    where
        Row: for<'row> sqlx::FromRow<'row, PgRow> + Send + Unpin,
    {
        let mut statement = sqlx::query_as::<_, Row>(query);
        for bind in binds {
            statement = statement.bind(*bind);
        }
        Ok(statement.fetch_all(&self.pool).await?)
    }

    /// Runs the built `lifefs` CLI on the run's database, for at most 120 s.
    ///
    /// # Errors
    /// The CLI could not start or ran over 120 s.
    pub async fn cli(&self, arguments: &[&str]) -> anyhow::Result<CliOutcome> {
        let output = Command::new(self.bin_dir.join("lifefs"))
            .args(arguments)
            .env("DATABASE_URL", &self.database_url)
            .env("LIFEFS_LOG_DIR", self.run_dir.join("cli-logs"))
            .stdin(Stdio::null())
            .kill_on_drop(true)
            .output();
        let output = tokio::time::timeout(CLI_LIMIT, output)
            .await
            .with_context(|| {
                format!(
                    "lifefs {} ran over {} s",
                    arguments.join(" "),
                    CLI_LIMIT.as_secs()
                )
            })??;
        Ok(CliOutcome {
            exit_code: output.status.code(),
            stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
        })
    }

    /// Cuts or restores the server's link to Postgres. The kit's own queries are not affected.
    pub fn postgres(&self, state: LinkState) {
        self.link.set(state);
        say(format!("postgres link {state:?}"));
    }

    /// Reads the server's JSON-lines logs as they are now.
    ///
    /// # Errors
    /// The log folder could not be read.
    pub fn server_log(&self) -> anyhow::Result<ServerLog> {
        ServerLog::read(&self.run_dir.join("logs"))
    }

    /// Returns the labels of the checks that failed since the last call, and forgets them.
    pub fn take_failed_checks(&self) -> Vec<String> {
        self.failed_checks
            .lock()
            .map(|mut failed| std::mem::take(&mut *failed))
            .unwrap_or_default()
    }

    /// Stops the server, prints the log evidence, and closes the pools.
    pub async fn close(&self) {
        if let Some(mut server) = self.server.lock().await.take() {
            server.stop().await;
            match self.server_log() {
                Ok(log) => say(format!("server log: {}", log.summary())),
                Err(error) => say(format!("server log unreadable: {error}")),
            }
        }
        self.link.set(LinkState::Down);
        self.pool.close().await;
    }
}
