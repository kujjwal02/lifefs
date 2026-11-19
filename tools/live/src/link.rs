//! The server's link to Postgres: a TCP relay the scenario can cut. Cutting it is a Postgres
//! outage for this run only, while the shared container keeps serving every other run.
//!
//! Hand-written over tokio's `copy_bidirectional` because the switch must sit in the scenario's
//! process. Toxiproxy does the same with a second container and an HTTP control API.

use std::net::SocketAddr;

use tokio::net::{TcpListener, TcpStream};
use tokio::sync::watch;
use tokio::task::JoinHandle;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinkState {
    Up,
    /// Open connections close, and new ones close at once: the server reads an I/O error, as
    /// when Postgres stops.
    Down,
}

pub struct PostgresLink {
    port: u16,
    state: watch::Sender<LinkState>,
    relay: JoinHandle<()>,
}

impl PostgresLink {
    /// Listens on a free loopback port and relays each connection to `postgres`.
    ///
    /// # Errors
    /// No loopback port could be bound.
    pub async fn open(postgres: SocketAddr) -> std::io::Result<Self> {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let port = listener.local_addr()?.port();
        let (state, watcher) = watch::channel(LinkState::Up);
        let relay = tokio::spawn(relay(listener, postgres, watcher));
        Ok(Self { port, state, relay })
    }

    #[must_use]
    pub fn port(&self) -> u16 {
        self.port
    }

    pub fn set(&self, state: LinkState) {
        self.state.send_replace(state);
    }
}

impl Drop for PostgresLink {
    fn drop(&mut self) {
        self.state.send_replace(LinkState::Down);
        self.relay.abort();
    }
}

async fn relay(listener: TcpListener, postgres: SocketAddr, watcher: watch::Receiver<LinkState>) {
    while let Ok((client, _peer)) = listener.accept().await {
        if *watcher.borrow() == LinkState::Down {
            drop(client);
            continue;
        }
        tokio::spawn(carry(client, postgres, watcher.clone()));
    }
}

async fn carry(
    mut client: TcpStream,
    postgres: SocketAddr,
    mut watcher: watch::Receiver<LinkState>,
) {
    let Ok(mut upstream) = TcpStream::connect(postgres).await else {
        return;
    };
    tokio::select! {
        _copied = tokio::io::copy_bidirectional(&mut client, &mut upstream) => {}
        _cut = watcher.wait_for(|state| *state == LinkState::Down) => {}
    }
}
