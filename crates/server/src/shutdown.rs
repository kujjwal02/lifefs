//! What stops a running server: SIGINT, SIGTERM, and for the desktop app's own server, the end
//! of its stdin.

/// What stops the server besides SIGINT and SIGTERM.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StopWhen {
    Signal,
    /// Also when stdin closes. The desktop app holds the pipe, so the server stops when the app
    /// quits or crashes, and its Postgres with it.
    SignalOrStdinClosed,
}

/// Returns when the first stop in `stop_when` arrives.
pub(crate) async fn shutdown_signal(stop_when: StopWhen) {
    let interrupt = tokio::signal::ctrl_c();
    let stdin_closed = async {
        match stop_when {
            StopWhen::Signal => std::future::pending::<()>().await,
            StopWhen::SignalOrStdinClosed => stdin_closes().await,
        }
    };
    let terminate = async {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut signal) => {
                signal.recv().await;
            }
            // Without a SIGTERM handler, SIGINT still stops the server.
            Err(_unavailable) => std::future::pending::<()>().await,
        }
    };
    tokio::select! {
        _interrupted = interrupt => {}
        () = terminate => {}
        () = stdin_closed => {}
    }
}

/// Returns when stdin reaches its end or fails. The app writes nothing to the pipe, so any
/// bytes are read and dropped. The read runs on a detached thread: tokio's stdin read cannot be
/// cancelled, so after a signal stop the runtime would wait for the app to close the pipe.
async fn stdin_closes() {
    let Some(on_close) = watch_stdin() else {
        return std::future::pending().await;
    };
    if on_close.await.is_ok() {
        tracing::info!("stdin closed; the server stops");
    }
}

/// Starts the thread that reads stdin. `None` when the thread could not start.
fn watch_stdin() -> Option<tokio::sync::oneshot::Receiver<()>> {
    let (closed, on_close) = tokio::sync::oneshot::channel::<()>();
    let spawned = std::thread::Builder::new()
        .name("stdin-watch".to_owned())
        .spawn(move || {
            read_until_closed();
            // The receiver is gone when a signal stopped the server first.
            closed.send(()).ok();
        });
    if spawned.is_err() {
        tracing::error!(
            error.kind = "server.stdin_watch_failed",
            "could not watch stdin; only a signal stops the server"
        );
        return None;
    }
    Some(on_close)
}

/// Blocks until stdin reaches its end or fails.
fn read_until_closed() {
    use std::io::Read as _;
    let mut stdin = std::io::stdin().lock();
    let mut buffer = [0_u8; 64];
    while matches!(stdin.read(&mut buffer), Ok(1..)) {}
}
