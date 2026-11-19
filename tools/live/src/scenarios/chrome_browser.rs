//! Headless Chrome with the built extension, driven by `tools/live/chrome/drive.ts`, and the
//! desktop's part of the chain: the kit is the native host Chrome starts, and a drain loop
//! uploads the host's outbox to the server as the desktop's drainer does.

use std::collections::BTreeMap;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use anyhow::{Context as _, bail};
use lifefs_outbox::Outbox;
use reqwest::Method;
use serde::de::{DeserializeOwned, IgnoredAny};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader, Lines};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};

use crate::live::Live;
use crate::narrate::say;

const ANSWER_LIMIT: Duration = Duration::from_secs(45);
const BUILD_LIMIT: Duration = Duration::from_secs(180);
const DRAIN_EVERY: Duration = Duration::from_millis(300);
const DRAIN_BATCH: usize = 100;
/// Set it to use another Chrome build.
const CHROME_VARIABLE: &str = "LIFEFS_LIVE_CHROME";
const GOOGLE_CHROME: &str = "/usr/bin/google-chrome";

pub struct Browser {
    child: Child,
    input: ChildStdin,
    answers: Lines<BufReader<ChildStdout>>,
}

impl Browser {
    /// Builds the extension, writes the host launcher, and starts Chrome through the driver.
    ///
    /// # Errors
    /// The build, the browser lookup or the driver start failed.
    pub async fn start(live: &Live, host_dir: &Path) -> anyhow::Result<Self> {
        let repo = std::env::current_dir()?;
        let extension = repo.join("apps/extension");
        let built = tokio::time::timeout(
            BUILD_LIMIT,
            Command::new("bun")
                .args(["run", "build"])
                .current_dir(&extension)
                .stdout(Stdio::null())
                .kill_on_drop(true)
                .status(),
        )
        .await
        .context("the extension build ran over 180 s")??;
        anyhow::ensure!(built.success(), "the extension build failed: {built}");
        let chrome_dir = live.run_dir().join("chrome");
        std::fs::create_dir_all(&chrome_dir)?;
        let launcher = chrome_dir.join("host-launcher.sh");
        std::fs::write(
            &launcher,
            format!(
                "#!/bin/sh\nLIFEFS_DATA_DIR='{}' exec '{}' \"$@\"\n",
                host_dir.display(),
                live.bin_dir().join("lifefs-live").display()
            ),
        )?;
        std::fs::set_permissions(&launcher, std::fs::Permissions::from_mode(0o755))?;
        let chrome = chrome_binary();
        say(format!("chrome: {}", chrome.display()));
        let mut child = Command::new("bun")
            .arg(repo.join("tools/live/chrome/drive.ts"))
            .arg(&chrome_dir)
            .arg(&launcher)
            .arg(extension.join("dist"))
            .arg(&chrome)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(std::fs::File::create(chrome_dir.join("driver-stderr.log"))?)
            .kill_on_drop(true)
            .spawn()
            .context("starting the Chrome driver with bun")?;
        let input = child.stdin.take().context("driver stdin")?;
        let output = child.stdout.take().context("driver stdout")?;
        Ok(Self {
            child,
            input,
            answers: BufReader::new(output).lines(),
        })
    }

    /// Sends one command and returns the driver's typed answer.
    ///
    /// # Errors
    /// The driver failed the command, died, did not answer within 45 s, or answered in another
    /// shape.
    pub async fn ask<T: DeserializeOwned>(
        &mut self,
        command: &DriverCommand<'_>,
    ) -> anyhow::Result<T> {
        let name = command.name();
        self.input
            .write_all(format!("{}\n", serde_json::to_string(command)?).as_bytes())
            .await?;
        self.input.flush().await?;
        let line = tokio::time::timeout(ANSWER_LIMIT, self.answers.next_line())
            .await
            .with_context(|| format!("driver command {name} ran over 45 s"))??
            .with_context(|| format!("the driver exited during {name}"))?;
        let reply: Reply<T> = serde_json::from_str(&line)
            .with_context(|| format!("driver answer to {name} has another shape"))?;
        match reply {
            Reply {
                ok: true,
                answer: Some(answer),
                ..
            } => Ok(answer),
            Reply { error, .. } => bail!(
                "driver command {name} failed: {}",
                error.unwrap_or_else(|| "no answer".to_owned())
            ),
        }
    }

    /// Sends a command whose answer the scenario does not read.
    ///
    /// # Errors
    /// As [`Browser::ask`].
    pub async fn act(&mut self, command: &DriverCommand<'_>) -> anyhow::Result<()> {
        self.ask::<IgnoredAny>(command).await.map(|_answer| ())
    }

    pub async fn quit(mut self) {
        let _answer = self.act(&DriverCommand::Quit).await;
        let _waited = tokio::time::timeout(Duration::from_secs(10), self.child.wait()).await;
    }
}

/// A command to `drive.ts`, one JSON line.
#[derive(Serialize)]
#[serde(tag = "command", rename_all = "snake_case")]
pub enum DriverCommand<'a> {
    /// Opens `https://meet.google.com/<code>` in a new tab and waits for its session.
    Open {
        tab: &'a str,
        code: &'a str,
    },
    /// The tab's session, from its sessionStorage.
    Session {
        tab: &'a str,
    },
    Leave {
        tab: &'a str,
    },
    Reload {
        tab: &'a str,
    },
    Crash {
        tab: &'a str,
    },
    Close {
        tab: &'a str,
    },
    /// The worker's session book and queue.
    Book,
    Quit,
}

impl DriverCommand<'_> {
    fn name(&self) -> &'static str {
        match self {
            Self::Open { .. } => "open",
            Self::Session { .. } => "session",
            Self::Leave { .. } => "leave",
            Self::Reload { .. } => "reload",
            Self::Crash { .. } => "crash",
            Self::Close { .. } => "close",
            Self::Book => "book",
            Self::Quit => "quit",
        }
    }
}

#[derive(Deserialize)]
struct Reply<T> {
    ok: bool,
    answer: Option<T>,
    error: Option<String>,
}

#[derive(Deserialize)]
pub struct TabSession {
    pub session_id: String,
}

/// The worker's session book: each session's last seq and phase, and per session how many
/// lines wait for the host's ack.
#[derive(Deserialize)]
pub struct Book {
    pub sessions: Vec<BookSession>,
    pub queued: BTreeMap<String, u64>,
}

#[derive(Deserialize)]
pub struct BookSession {
    pub session_id: String,
    pub last_seq: u64,
    pub phase: String,
}

/// Google Chrome, unless `LIFEFS_LIVE_CHROME` names another build. The driver loads the
/// extension through CDP; Playwright's Chromium on the VM hangs on its first page.
fn chrome_binary() -> PathBuf {
    std::env::var_os(CHROME_VARIABLE).map_or_else(|| PathBuf::from(GOOGLE_CHROME), PathBuf::from)
}

/// Upload counts of the drain loop.
#[derive(Default)]
pub struct Drained {
    pub uploaded: AtomicUsize,
    pub failed_passes: AtomicUsize,
    /// Rows the last pass claimed. Zero after a pass means the outbox held nothing due.
    pub last_claimed: AtomicUsize,
}

/// Uploads the host's outbox every 300 ms, forever. A row the server does not take is released
/// and retried on the next pass, as the desktop's drainer retries.
pub async fn drain_forever(live: &Live, outbox_path: &Path, drained: &Drained) {
    loop {
        tokio::time::sleep(DRAIN_EVERY).await;
        match drain_once(live, outbox_path, drained).await {
            Ok(claimed) => drained.last_claimed.store(claimed, Ordering::SeqCst),
            Err(_error) => {
                drained.failed_passes.fetch_add(1, Ordering::SeqCst);
                drained.last_claimed.store(usize::MAX, Ordering::SeqCst);
            }
        }
    }
}

async fn drain_once(live: &Live, outbox_path: &Path, drained: &Drained) -> anyhow::Result<usize> {
    if !outbox_path.exists() {
        return Ok(0);
    }
    let outbox = Outbox::open(outbox_path)?;
    let rows = outbox.claim_batch(DRAIN_BATCH)?;
    let mut sent = Vec::new();
    let mut failure = None;
    for row in &rows {
        let payload: Value = serde_json::from_str(&row.upload.body)?;
        let body = json!({"stream_key": row.upload.stream_key,
                          "observed_at": row.upload.observed_at.to_string(), "payload": payload});
        let path = format!("/observations/meet/{}", row.upload.external_id);
        // No server between a kill and the restart reads as no answer.
        let status = match live.api(Method::PUT, &path, Some(&body)).await {
            Ok(reply) => reply.status,
            Err(_no_server) => 0,
        };
        if status / 100 != 2 {
            failure = Some(status);
            break;
        }
        sent.push(row.id);
    }
    outbox.mark_sent(&sent)?;
    let unsent: Vec<_> = rows.iter().skip(sent.len()).map(|row| row.id).collect();
    outbox.release(&unsent)?;
    drained.uploaded.fetch_add(sent.len(), Ordering::SeqCst);
    if let Some(status) = failure {
        bail!("PUT answered {status}");
    }
    Ok(rows.len())
}
