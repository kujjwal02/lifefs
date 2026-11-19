//! The machine's long-lived Postgres (the `just dev` compose container) and the databases a run
//! takes from it. A run gets a fresh database copied from a migrated template, so it pays for
//! neither a container start nor the migrations. The kit never touches any other database.

use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use anyhow::{Context as _, bail};
use jiff::Timestamp;
use lifefs_store::Store;
use sha2::{Digest as _, Sha256};
use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;
use tokio::process::Command;
use url::Url;

use crate::narrate::say;
use crate::wait;

/// Overrides the admin URL of the shared Postgres.
pub const POSTGRES_URL_ENV: &str = "LIFEFS_LIVE_POSTGRES";
const DEFAULT_POSTGRES_URL: &str = "postgres://lifefs@127.0.0.1:54329/postgres";
/// The container `docker compose up postgres` creates from `compose.yaml` (project `lifefs-dev`).
const CONTAINER: &str = "lifefs-dev-postgres-1";
const CONNECT_TIMEOUT: Duration = Duration::from_secs(3);
/// initdb takes about 3 s on an idle machine and about 60 s under seven agents' builds.
const START_LIMIT: Duration = Duration::from_secs(120);
const DOCKER_LIMIT: Duration = Duration::from_secs(60);
/// A run database older than this belongs to a run that was killed before it could drop it.
const ABANDONED_AFTER_S: i64 = 6 * 3600;
const RUN_PREFIX: &str = "lifefs_run_";
const TEMPLATE_PREFIX: &str = "lifefs_tmpl_";

pub struct SharedPostgres {
    admin: PgPool,
    admin_url: Url,
    /// The worktree name, so concurrent worktrees keep their own template and runs.
    worktree: String,
}

/// A database that belongs to one run. `url` reaches it directly, not through the link.
#[derive(Clone)]
pub struct RunDatabase {
    pub name: String,
    pub url: String,
}

impl SharedPostgres {
    /// Connects to the shared Postgres. Starts its container first when it does not answer.
    ///
    /// # Errors
    /// The container did not start, or Postgres did not answer within 120 s. The error holds
    /// the tail of `docker logs`.
    pub async fn reach(repo: &Path, worktree: &str) -> anyhow::Result<Self> {
        let admin_url = std::env::var(POSTGRES_URL_ENV)
            .unwrap_or_else(|_unset| DEFAULT_POSTGRES_URL.to_owned());
        let admin_url =
            Url::parse(&admin_url).with_context(|| format!("{POSTGRES_URL_ENV} is not a URL"))?;
        let admin = match connect(&admin_url).await {
            Ok(pool) => pool,
            Err(_refused) => {
                start_container(repo).await?;
                let answered = wait::until(
                    "the shared Postgres to accept connections",
                    START_LIMIT,
                    || async { Ok(connect(&admin_url).await.ok()) },
                )
                .await;
                match answered {
                    Ok(pool) => pool,
                    Err(error) => bail!("{error}\n{}", container_log_tail().await),
                }
            }
        };
        Ok(Self {
            admin,
            admin_url,
            worktree: worktree.to_owned(),
        })
    }

    /// Creates `lifefs_run_<worktree>_<unix s>_<pid>` from this worktree's migrated template.
    ///
    /// # Errors
    /// A migration failed, or Postgres refused a statement.
    pub async fn fresh_database(&self) -> anyhow::Result<RunDatabase> {
        let template = self.migrated_template().await?;
        let name = format!(
            "{RUN_PREFIX}{}_{}_{}",
            self.worktree,
            Timestamp::now().as_second(),
            std::process::id()
        );
        self.database_statement(format!(
            "CREATE DATABASE \"{name}\" TEMPLATE \"{template}\""
        ))
        .await
        .with_context(|| format!("creating {name} from {template}"))?;
        Ok(RunDatabase {
            url: self.url_of(&name),
            name,
        })
    }

    /// Drops the run's database, closing any connection still open on it.
    ///
    /// # Errors
    /// Postgres refused the drop.
    pub async fn drop_database(&self, database: &RunDatabase) -> anyhow::Result<()> {
        self.drop_named(&database.name).await
    }

    /// Drops this worktree's run databases that a killed run left behind. Returns how many.
    ///
    /// # Errors
    /// Postgres refused the listing or a drop.
    pub async fn sweep_abandoned(&self) -> anyhow::Result<usize> {
        let prefix = format!("{RUN_PREFIX}{}_", self.worktree);
        let names: Vec<String> = sqlx::query_scalar(
            "SELECT datname::text FROM pg_database WHERE starts_with(datname, $1)",
        )
        .bind(&prefix)
        .fetch_all(&self.admin)
        .await?;
        let now_s = Timestamp::now().as_second();
        let mut dropped = 0;
        for name in names {
            let created_s = name
                .strip_prefix(&prefix)
                .and_then(|rest| rest.split('_').next())
                .and_then(|seconds| seconds.parse::<i64>().ok());
            if created_s.is_some_and(|created_s| now_s - created_s > ABANDONED_AFTER_S) {
                self.drop_named(&name).await?;
                dropped += 1;
            }
        }
        Ok(dropped)
    }

    /// Drops the templates and run databases of worktrees whose key is not in `live_keys`: a
    /// deleted worktree leaves them behind, and no later run of any other worktree sweeps them.
    /// A copy of the repo under a folder layout the sweep does not list looks departed, so a
    /// database is dropped only when nothing uses it: a run database's process (the pid in its
    /// name) is gone and Postgres finds no session open on it. Returns how many it dropped.
    ///
    /// # Errors
    /// Postgres refused the listing or a drop.
    pub async fn sweep_departed(&self, live_keys: &[String]) -> anyhow::Result<usize> {
        let names: Vec<String> = sqlx::query_scalar(
            "SELECT datname::text FROM pg_database WHERE starts_with(datname, $1) OR starts_with(datname, $2)",
        )
        .bind(RUN_PREFIX)
        .bind(TEMPLATE_PREFIX)
        .fetch_all(&self.admin)
        .await?;
        let mut dropped = 0;
        for name in names {
            let key = if let Some(rest) = name.strip_prefix(TEMPLATE_PREFIX) {
                Some(rest)
            } else {
                // `<key>_<unix s>_<pid>`: the key has underscores, so cut from the right.
                name.strip_prefix(RUN_PREFIX)
                    .and_then(|rest| rest.rsplitn(3, '_').nth(2))
            };
            let is_departed = key.is_some_and(|key| !live_keys.iter().any(|live| live == key));
            if is_departed && !is_run_of_live_process(&name) && self.drop_if_unused(&name).await? {
                dropped += 1;
            }
        }
        Ok(dropped)
    }

    /// Drops without `FORCE`: Postgres refuses a database with a session, with no gap between a
    /// check and the drop. Returns false when it is in use and stays.
    async fn drop_if_unused(&self, name: &str) -> anyhow::Result<bool> {
        match (self.database_statement(format!("DROP DATABASE IF EXISTS \"{name}\""))).await {
            Ok(()) => Ok(true),
            Err(error) if is_in_use(&error) => {
                say(format!("{name} is in use; kept"));
                Ok(false)
            }
            Err(error) => Err(error).with_context(|| format!("dropping {name}")),
        }
    }

    pub fn host_port(&self) -> anyhow::Result<std::net::SocketAddr> {
        let host = self
            .admin_url
            .host_str()
            .context("the Postgres URL has no host")?;
        let port = self.admin_url.port().unwrap_or(5432);
        let address = format!("{host}:{port}");
        address
            .parse()
            .with_context(|| format!("the Postgres host {address} is not an IP address and port"))
    }

    pub async fn close(&self) {
        self.admin.close().await;
    }

    /// Migrates `lifefs_tmpl_<worktree>`, creating it on first use and remaking it when a branch
    /// changed an applied migration. An advisory lock keeps two runs of one worktree apart.
    async fn migrated_template(&self) -> anyhow::Result<String> {
        let name = format!("{TEMPLATE_PREFIX}{}", self.worktree);
        let mut lock = self.admin.acquire().await?;
        sqlx::query("SELECT pg_advisory_lock(hashtext($1))")
            .bind(&name)
            .execute(&mut *lock)
            .await?;
        let migrated = self.migrate_template(&name).await;
        sqlx::query("SELECT pg_advisory_unlock(hashtext($1))")
            .bind(&name)
            .execute(&mut *lock)
            .await?;
        migrated.map(|()| name)
    }

    async fn migrate_template(&self, name: &str) -> anyhow::Result<()> {
        let exists: bool =
            sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM pg_database WHERE datname = $1)")
                .bind(name)
                .fetch_one(&self.admin)
                .await?;
        if !exists {
            self.database_statement(format!("CREATE DATABASE \"{name}\""))
                .await?;
        }
        if let Err(error) = self.migrate_once(name).await {
            say(format!(
                "template {name} did not migrate ({error}); remaking it"
            ));
            self.drop_named(name).await?;
            self.database_statement(format!("CREATE DATABASE \"{name}\""))
                .await?;
            self.migrate_once(name)
                .await
                .with_context(|| format!("migrating a new {name}"))?;
        }
        Ok(())
    }

    async fn migrate_once(&self, name: &str) -> anyhow::Result<()> {
        let store = Store::connect(&self.url_of(name)).await?;
        let migrated = store.migrate().await;
        drop(store);
        // CREATE DATABASE ... TEMPLATE fails while any session is open on the template, and a
        // dropped pool closes its connections in the background.
        sqlx::query("SELECT pg_terminate_backend(pid) FROM pg_stat_activity WHERE datname = $1 AND pid <> pg_backend_pid()")
            .bind(name)
            .execute(&self.admin)
            .await?;
        Ok(migrated?)
    }

    async fn drop_named(&self, name: &str) -> anyhow::Result<()> {
        self.database_statement(format!("DROP DATABASE IF EXISTS \"{name}\" WITH (FORCE)"))
            .await
            .with_context(|| format!("dropping {name}"))
    }

    /// CREATE and DROP DATABASE take no bind parameters. The kit builds every database name from
    /// [a-z0-9_] only (`worktree_key`, digits and fixed prefixes), so quoting it is enough.
    async fn database_statement(&self, statement: String) -> anyhow::Result<()> {
        sqlx::query(sqlx::AssertSqlSafe(statement))
            .execute(&self.admin)
            .await?;
        Ok(())
    }

    fn url_of(&self, database: &str) -> String {
        let mut url = self.admin_url.clone();
        url.set_path(database);
        url.to_string()
    }
}

/// Postgres refuses to drop a database with open sessions: SQLSTATE 55006, `object_in_use`.
fn is_in_use(error: &anyhow::Error) -> bool {
    let code = error.downcast_ref::<sqlx::Error>();
    code.and_then(|error| error.as_database_error())
        .and_then(sqlx::error::DatabaseError::code)
        .is_some_and(|code| code == "55006")
}

/// Whether `name` is a run database (`<prefix><key>_<unix s>_<pid>`) whose process still runs on
/// this machine. The Postgres container and every kit run share one machine, so the pid means the
/// same process to both. A process owned by another user answers "not permitted", which also
/// means it lives.
fn is_run_of_live_process(name: &str) -> bool {
    let Some(pid) = name
        .strip_prefix(RUN_PREFIX)
        .and_then(|rest| rest.rsplit('_').next())
        .and_then(|pid| pid.parse::<i32>().ok())
        .and_then(rustix::process::Pid::from_raw)
    else {
        return false;
    };
    !matches!(
        rustix::process::test_kill_process(pid),
        Err(rustix::io::Errno::SRCH)
    )
}

/// A database-name key for one worktree folder: its name, cut to fit Postgres's 63-byte
/// identifier limit, then 8 hex digits of a hash of the full path. Two worktrees whose names
/// share a long prefix must not share a template, because each run remakes the template when
/// the branch's migrations differ.
#[must_use]
pub fn worktree_key(repo: &Path) -> String {
    const NAME_CHARS: usize = 15;
    let folder_name = repo
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("lifefs");
    let readable: String = folder_name
        .to_ascii_lowercase()
        .chars()
        .map(|letter| {
            if letter.is_ascii_alphanumeric() {
                letter
            } else {
                '_'
            }
        })
        .take(NAME_CHARS)
        .collect();
    let digest = Sha256::digest(repo.as_os_str().as_encoded_bytes());
    let path_hash = digest
        .first_chunk::<4>()
        .map_or(0, |bytes| u32::from_be_bytes(*bytes));
    format!("{readable}_{path_hash:08x}")
}

async fn connect(url: &Url) -> Result<PgPool, sqlx::Error> {
    PgPoolOptions::new()
        .max_connections(2)
        .acquire_timeout(CONNECT_TIMEOUT)
        .connect(url.as_str())
        .await
}

/// Starts the stopped container, or creates it with compose when it does not exist. Never
/// recreates a running one.
async fn start_container(repo: &Path) -> anyhow::Result<()> {
    let status = docker(&["inspect", "-f", "{{.State.Status}}", CONTAINER]).await;
    match status {
        Ok(state) if state.trim() == "running" => {
            say(format!("{CONTAINER} runs but does not answer yet"));
        }
        Ok(state) => {
            say(format!("{CONTAINER} is {}; starting it", state.trim()));
            docker(&["start", CONTAINER]).await?;
        }
        Err(_missing) => {
            say(format!(
                "{CONTAINER} does not exist; creating it from compose.yaml"
            ));
            let compose = repo.join("compose.yaml");
            let compose = compose.to_str().context("the repo path is not UTF-8")?;
            docker(&["compose", "-f", compose, "up", "-d", "postgres"]).await?;
        }
    }
    Ok(())
}

async fn container_log_tail() -> String {
    match docker(&["logs", "--tail", "20", CONTAINER]).await {
        Ok(tail) => format!("docker logs --tail 20 {CONTAINER}:\n{tail}"),
        Err(error) => format!("docker logs failed: {error}"),
    }
}

/// Runs one docker command for at most 60 s and returns its stdout and stderr.
async fn docker(arguments: &[&str]) -> anyhow::Result<String> {
    let child = Command::new("docker")
        .args(arguments)
        .stdin(Stdio::null())
        .kill_on_drop(true)
        .output();
    let output = tokio::time::timeout(DOCKER_LIMIT, child)
        .await
        .with_context(|| {
            format!(
                "docker {} took over {} s",
                arguments.join(" "),
                DOCKER_LIMIT.as_secs()
            )
        })??;
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    if !output.status.success() {
        bail!("docker {} failed: {}", arguments.join(" "), text.trim());
    }
    Ok(text)
}
