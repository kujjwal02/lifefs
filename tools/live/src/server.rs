//! The built `lifefs-server` for one run: its config with short timers, a free port, a bounded
//! readiness wait and a graceful stop. Its stderr and JSON-lines logs stay in the run folder.

use std::fs::File;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use anyhow::{Context as _, bail};
use lifefs_core::IdleFloor;
use serde::Serialize;
use tokio::process::{Child, Command};

use crate::wait;

const READY_LIMIT: Duration = Duration::from_secs(60);
const STOP_LIMIT: Duration = Duration::from_secs(10);
const PROBE_TIMEOUT: Duration = Duration::from_secs(2);

/// The server timers a scenario sets. The server's own minimums apply: poll 100 ms, sweep 1 s,
/// and the idle timeout must exceed the sweep interval.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[expect(
    clippy::struct_field_names,
    reason = "the names match the server config fields"
)]
pub struct Timers {
    pub poll_interval_ms: u64,
    pub idle_sweep_interval_ms: u64,
    pub idle_timeout_ms: u32,
}

impl Timers {
    /// Short enough that a call ends idle in seconds, not the production 5 min.
    pub const SHORT: Self = Self {
        poll_interval_ms: 200,
        idle_sweep_interval_ms: 1_000,
        idle_timeout_ms: 10_000,
    };
}

pub struct Server {
    binary: PathBuf,
    config_path: PathBuf,
    stderr_path: PathBuf,
    base_url: String,
    timers: Timers,
    child: Option<Child>,
}

#[derive(Serialize)]
struct ConfigFile<'a> {
    listen_addr: String,
    secrets_key_path: &'a Path,
    database: DatabaseSection<'a>,
    logs: LogsSection<'a>,
    worker: WorkerSection,
    calls: CallsSection,
}

#[derive(Serialize)]
struct DatabaseSection<'a> {
    kind: &'static str,
    url: &'a str,
}

#[derive(Serialize)]
struct LogsSection<'a> {
    sink: &'static str,
    dir: &'a Path,
}

#[derive(Serialize)]
struct WorkerSection {
    poll_interval_ms: u64,
}

#[derive(Serialize)]
#[expect(
    clippy::struct_field_names,
    reason = "the names match the server config fields"
)]
struct CallsSection {
    idle_sweep_interval_ms: u64,
    idle_timeout_ms: u32,
    idle_floor: IdleFloor,
}

impl Server {
    /// Writes the config into `run_dir`, then starts the server and waits until `/health`
    /// answers. `secrets_key` must exist.
    ///
    /// # Errors
    /// No free port, the config could not be written, the server exited, or it did not answer
    /// within 60 s. The error holds the tail of its stderr.
    pub async fn start(
        binary: PathBuf,
        run_dir: &Path,
        database_url: &str,
        secrets_key: &Path,
        timers: Timers,
    ) -> anyhow::Result<Self> {
        let port = free_port()?;
        let log_dir = run_dir.join("logs");
        std::fs::create_dir_all(&log_dir)?;
        let config = ConfigFile {
            listen_addr: format!("127.0.0.1:{port}"),
            database: DatabaseSection {
                kind: "external",
                url: database_url,
            },
            secrets_key_path: secrets_key,
            logs: LogsSection {
                sink: "daily_files",
                dir: &log_dir,
            },
            worker: WorkerSection {
                poll_interval_ms: timers.poll_interval_ms,
            },
            calls: CallsSection {
                idle_sweep_interval_ms: timers.idle_sweep_interval_ms,
                idle_timeout_ms: timers.idle_timeout_ms,
                // The 10 s limit is under the heartbeat floor on purpose: a drill ends calls idle.
                idle_floor: IdleFloor::DrillOverride,
            },
        };
        let config_path = run_dir.join("server.toml");
        std::fs::write(&config_path, toml::to_string(&config)?)?;
        let mut server = Self {
            binary,
            config_path,
            stderr_path: run_dir.join("server-stderr.log"),
            base_url: format!("http://127.0.0.1:{port}"),
            timers,
            child: None,
        };
        server.launch().await?;
        Ok(server)
    }

    #[must_use]
    pub fn timers(&self) -> Timers {
        self.timers
    }

    #[must_use]
    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    /// Sends SIGTERM, waits up to 10 s for the graceful shutdown, then kills.
    pub async fn stop(&mut self) {
        let Some(mut child) = self.child.take() else {
            return;
        };
        if let Some(pid) = child.id() {
            // The workspace forbids unsafe code, so the signal goes through kill(1).
            let _sent = Command::new("kill")
                .args(["-TERM", &pid.to_string()])
                .status()
                .await;
        }
        if tokio::time::timeout(STOP_LIMIT, child.wait())
            .await
            .is_err()
        {
            let _killed = child.kill().await;
        }
    }

    /// Sends SIGKILL, as a crash would: no graceful shutdown runs.
    pub async fn kill(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _killed = child.kill().await;
        }
    }

    async fn launch(&mut self) -> anyhow::Result<()> {
        let stderr = File::options()
            .create(true)
            .append(true)
            .open(&self.stderr_path)?;
        let mut child = Command::new(&self.binary)
            .arg("serve")
            .arg("--config")
            .arg(&self.config_path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(stderr)
            .kill_on_drop(true)
            .spawn()
            .with_context(|| format!("starting {}", self.binary.display()))?;
        let http = reqwest::Client::builder().timeout(PROBE_TIMEOUT).build()?;
        let health = format!("{}/health", self.base_url);
        let answered = wait::until("the server to answer /health", READY_LIMIT, || {
            let probe = http.get(&health).send();
            async move { Ok(probe.await.ok().map(|_answered| ())) }
        });
        let ready = tokio::select! {
            exited = child.wait() => match exited {
                Ok(status) => Err(anyhow::anyhow!("the server exited with {status}")),
                Err(error) => Err(error.into()),
            },
            answered = answered => answered,
        };
        self.child = Some(child);
        if let Err(error) = ready {
            self.stop().await;
            bail!(
                "{error}\nserver stderr, last lines:\n{}",
                tail(&self.stderr_path, 10)
            );
        }
        Ok(())
    }
}

/// Binds port 0 and gives the port back. The server binds it a moment later.
fn free_port() -> std::io::Result<u16> {
    let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
    Ok(listener.local_addr()?.port())
}

fn tail(path: &Path, line_count: usize) -> String {
    let text = std::fs::read_to_string(path).unwrap_or_default();
    let lines: Vec<&str> = text.lines().collect();
    lines
        .get(lines.len().saturating_sub(line_count)..)
        .unwrap_or_default()
        .join("\n")
}
