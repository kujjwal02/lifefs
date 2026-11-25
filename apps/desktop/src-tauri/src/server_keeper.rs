//! Keeps the app's own `lifefs-server` running: writes its config, spawns it, waits for
//! `/health`, checks it while it runs, starts it again when it exits or stops answering, and
//! stops it when the app quits. The server starts its own Postgres and stops it when it stops. A
//! server left by an app that crashed sees its stdin close and stops on its own. The server is a
//! child process, not a part of the app, so a crash there cannot take the app down. Its lifecycle
//! is `ServerHost` in `server_host`.

use std::fs::File;
use std::net::{Ipv4Addr, SocketAddr, TcpListener};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use tauri::{AppHandle, Manager as _};

mod health;

use self::health::{Probe, check};
use crate::DesktopState;
use crate::server_host::{RefusedServerEvent, ServerHost, ServerHostEvent, StartRefusal};
use crate::server_source::{OwnServer, PgvectorFiles};
use crate::sibling_binary::{self, SiblingBinary};
use crate::tray::{self, Rebuild};

const CHECK_EVERY: Duration = Duration::from_secs(1);
/// How often a running server's `/health` is asked.
const HEALTH_EVERY: Duration = Duration::from_secs(10);
/// A server left by an app that crashed frees the port once its stdin closes and it stops. A
/// port still taken after this is another program's. The server's claim on its folder, not this
/// wait, keeps two servers off one database.
const PORT_WAIT: Duration = Duration::from_secs(10);
/// The server finishes its open requests, then stops Postgres; this bounds both.
const STOP_WAIT: Duration = Duration::from_secs(20);
const STOP_CHECK_EVERY: Duration = Duration::from_millis(50);
/// Lines the server writes before its log files open, such as a config it refuses. Emptied at
/// each launch, so it holds this launch's starts only.
const EARLY_OUTPUT_FILE_NAME: &str = "server-stderr.log";

/// The running child, so the app's quit can stop it. The child sits beside the state rather
/// than in it because `step` stays pure and the child is IO.
pub struct ServerProcess {
    held: Mutex<Held>,
}

struct Held {
    state: ServerHost,
    child: Option<Child>,
}

/// What a spawn needs.
struct Launch {
    binary: PathBuf,
    config: PathBuf,
    early_output: PathBuf,
    port: u16,
}

/// Starts the keeper for the app's own server. The menu shows its state from here on.
pub fn start(app: &AppHandle, own: &OwnServer) {
    app.manage(ServerProcess {
        held: Mutex::new(Held {
            state: ServerHost::Due { failed_starts: 0 },
            child: None,
        }),
    });
    show(app, ServerHost::Due { failed_starts: 0 });
    let launch = prepare(app, own);
    tauri::async_runtime::spawn(keep(app.clone(), launch));
}

fn prepare(app: &AppHandle, own: &OwnServer) -> Result<Launch, StartRefusal> {
    let Ok(binary) = sibling_binary::locate(SiblingBinary::Server) else {
        crate::log::error(
            "server.binary_missing",
            "the lifefs-server binary was not found",
        );
        return Err(StartRefusal::ServerMissing);
    };
    let Some(pgvector) = pgvector_files(app) else {
        crate::log::error(
            "server.pgvector_missing",
            "the bundle holds no pgvector files",
        );
        return Err(StartRefusal::PgvectorMissing);
    };
    let logs = app.state::<DesktopState>().dirs().logs();
    let config = own.write_config(&logs, &pgvector).map_err(|error| {
        crate::log::error(
            "server.config_unwritable",
            &format!("could not write the server config: {error}"),
        );
        StartRefusal::ConfigUnwritable
    })?;
    let early_output = logs.join(EARLY_OUTPUT_FILE_NAME);
    if let Err(error) = File::create(&early_output) {
        crate::log::warn(
            "server.early_output_unwritable",
            &format!("could not empty {}: {error}", early_output.display()),
        );
    }
    Ok(Launch {
        binary,
        config,
        early_output,
        port: own.port,
    })
}

/// Tauri signs the library as a framework in `Contents/Frameworks` and copies the scripts to
/// `Contents/Resources/pgvector`; `stage-pgvector.sh` builds both.
fn pgvector_files(app: &AppHandle) -> Option<PgvectorFiles> {
    let executable = std::env::current_exe().ok()?;
    let contents = executable.parent()?.parent()?;
    let files = PgvectorFiles {
        library: contents.join("Frameworks").join("vector.dylib"),
        sql_dir: app.path().resource_dir().ok()?.join("pgvector"),
    };
    (files.library.is_file() && files.sql_dir.is_dir()).then_some(files)
}

async fn keep(app: AppHandle, launch: Result<Launch, StartRefusal>) {
    let process = app.state::<ServerProcess>();
    let mut checked_at = Instant::now();
    loop {
        let state = process.state();
        let event = match state {
            ServerHost::Failed(_) | ServerHost::Stopping | ServerHost::Stopped => return,
            ServerHost::Due { .. } => Some(match &launch {
                Ok(launch) => spawn_when_port_free(&process, launch).await,
                Err(refusal) => ServerHostEvent::Refused(*refusal),
            }),
            ServerHost::Starting { .. } => Some(check(&app, &process, Probe::Listening).await),
            ServerHost::Ready { .. } if checked_at.elapsed() >= HEALTH_EVERY => {
                checked_at = Instant::now();
                Some(check(&app, &process, Probe::Installed).await)
            }
            ServerHost::Ready { .. } => process.exited_at(),
            ServerHost::Unresponsive { .. } => Some(process.kill_unresponsive()),
            ServerHost::Restarting { until, .. } => {
                (Instant::now() >= until).then_some(ServerHostEvent::WaitEnded)
            }
        };
        if let Some(event) = event {
            let to = process.apply(event);
            show(&app, to);
            if matches!(to, ServerHost::Ready { .. }) && !matches!(state, ServerHost::Ready { .. })
            {
                // The server wrote the token files before it answered; the menu, the drainer
                // and the windows read them now.
                crate::server_watch::reconnect(&app).await;
            }
        }
        tokio::time::sleep(CHECK_EVERY).await;
    }
}

async fn spawn_when_port_free(process: &ServerProcess, launch: &Launch) -> ServerHostEvent {
    let deadline = Instant::now() + PORT_WAIT;
    while !is_port_free(launch.port) {
        if Instant::now() >= deadline {
            crate::log::error(
                "server.port_taken",
                "another program listens on the server port",
            );
            return ServerHostEvent::Refused(StartRefusal::PortTaken { port: launch.port });
        }
        tokio::time::sleep(CHECK_EVERY).await;
    }
    process.spawn(launch)
}

fn is_port_free(port: u16) -> bool {
    TcpListener::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, port))).is_ok()
}

impl ServerProcess {
    fn state(&self) -> ServerHost {
        self.held
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .state
    }

    /// Spawns under the lock, so a quit that came during the port wait spawns nothing.
    fn spawn(&self, launch: &Launch) -> ServerHostEvent {
        let mut held = self.held.lock().unwrap_or_else(PoisonError::into_inner);
        let at = Instant::now();
        match held.state {
            ServerHost::Due { .. } => {}
            ServerHost::Starting { .. }
            | ServerHost::Ready { .. }
            | ServerHost::Unresponsive { .. }
            | ServerHost::Restarting { .. }
            | ServerHost::Failed(_)
            | ServerHost::Stopping
            | ServerHost::Stopped => return ServerHostEvent::SpawnFailed { at },
        }
        match spawn(launch) {
            Ok(child) => {
                held.child = Some(child);
                ServerHostEvent::Spawned { at }
            }
            Err(error) => {
                crate::log::error(
                    "server.spawn_failed",
                    &format!("could not spawn lifefs-server: {error}"),
                );
                ServerHostEvent::SpawnFailed { at }
            }
        }
    }

    /// `Exited` when the child is gone, with its exit status logged. A child that cannot be
    /// polled counts as gone, so a new one starts.
    fn exited_at(&self) -> Option<ServerHostEvent> {
        let mut held = self.held.lock().unwrap_or_else(PoisonError::into_inner);
        let status = match held.child.as_mut().map(Child::try_wait) {
            // Still running, or `close` took the child to stop it and steps the exit itself.
            Some(Ok(None)) | None => return None,
            Some(Ok(Some(status))) => status.to_string(),
            Some(Err(error)) => format!("could not be polled: {error}"),
        };
        held.child = None;
        crate::log::warn("server.exited", &format!("lifefs-server exited: {status}"));
        Some(ServerHostEvent::Exited { at: Instant::now() })
    }

    /// Kills a server that stopped answering. Its Postgres stays until the next start stops it.
    fn kill_unresponsive(&self) -> ServerHostEvent {
        let child = self
            .held
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .child
            .take();
        crate::log::warn(
            "server.unresponsive",
            "lifefs-server stopped answering; killing it",
        );
        if let Some(child) = child {
            kill(child);
        }
        ServerHostEvent::Exited { at: Instant::now() }
    }

    fn apply(&self, event: ServerHostEvent) -> ServerHost {
        let mut held = self.held.lock().unwrap_or_else(PoisonError::into_inner);
        held.state = transition(held.state, event);
        held.state
    }

    /// Stops the server, for the app's quit: closes its stdin, so it finishes its requests and
    /// stops Postgres, then waits up to `STOP_WAIT` before it kills it. A killed server leaves
    /// Postgres running; the next start stops it. The wait runs outside the lock, so the keeper
    /// sees `Stopping` and ends.
    pub fn close(&self) {
        let child = {
            let mut held = self.held.lock().unwrap_or_else(PoisonError::into_inner);
            held.state = transition(held.state, ServerHostEvent::AppQuit);
            held.child.take()
        };
        if let Some(mut child) = child {
            drop(child.stdin.take());
            let deadline = Instant::now() + STOP_WAIT;
            while matches!(child.try_wait(), Ok(None)) && Instant::now() < deadline {
                std::thread::sleep(STOP_CHECK_EVERY);
            }
            kill(child);
        }
        let mut held = self.held.lock().unwrap_or_else(PoisonError::into_inner);
        match held.state {
            ServerHost::Stopping => {
                held.state = transition(held.state, ServerHostEvent::Exited { at: Instant::now() });
            }
            ServerHost::Due { .. }
            | ServerHost::Starting { .. }
            | ServerHost::Ready { .. }
            | ServerHost::Unresponsive { .. }
            | ServerHost::Restarting { .. }
            | ServerHost::Failed(_)
            | ServerHost::Stopped => {}
        }
    }
}

fn kill(mut child: Child) {
    // An error means it already exited.
    child.kill().ok();
    child.wait().ok();
}

fn spawn(launch: &Launch) -> std::io::Result<Child> {
    let early_output = File::options()
        .create(true)
        .append(true)
        .open(&launch.early_output)?;
    Command::new(&launch.binary)
        .arg("serve")
        .arg("--config")
        .arg(&launch.config)
        .arg("--stop-when-stdin-closes")
        // The pipe closes at quit and when this process dies, crash included. The server then
        // stops serving, stops Postgres and exits.
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(early_output)
        .spawn()
}

/// What the menu says about the server, from the keeper's state.
fn show(app: &AppHandle, state: ServerHost) {
    let own_server = tray::model::OwnServerShown::of(state);
    tray::update(app, Rebuild::WhenChanged, |tray| {
        tray.own_server = own_server;
    });
}

/// Steps the state and logs a change of state. A refused event keeps the state.
fn transition(from: ServerHost, event: ServerHostEvent) -> ServerHost {
    match from.step(event) {
        Ok(to) => {
            // A health check that answers keeps `ready`; only a new state is worth a line.
            if from.name() != to.name() {
                log_changed(from, to);
            }
            to
        }
        Err(refused) => {
            log_refused(refused);
            from
        }
    }
}

fn log_changed(from: ServerHost, to: ServerHost) {
    tracing::info!(
        lifecycle.name = "own_server",
        lifecycle.from = from.name(),
        lifecycle.to = to.name(),
        "the app's server changed state"
    );
}

fn log_refused(RefusedServerEvent { from, event }: RefusedServerEvent) {
    tracing::warn!(
        lifecycle.name = "own_server",
        lifecycle.from = from.name(),
        lifecycle.event = event.name(),
        error.kind = "lifecycle.refused",
        "the app's server state refused an event"
    );
}
