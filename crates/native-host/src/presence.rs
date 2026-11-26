//! Whether the extension reaches this Mac, for the app's Settings. The host is the only process
//! that hears the extension, so it stores each hello in the outbox and, while a port stays open,
//! moves its last-seen time on. The app reads the row back through `extension_presence`.
//!
//! A failed write costs only the Settings row, never a call event, so it is logged and the port
//! goes on.

use std::str::FromStr as _;
use std::time::{Duration, Instant};

use jiff::Timestamp;
use lifefs_outbox::{ExtensionHello, Outbox, OutboxError};

use crate::message::ExtensionBrowser;

/// How often an open port moves the last-seen time on. A call holds the port for hours and sends
/// no second hello, so without this the app would call a busy extension stale.
const SEEN_EVERY: Duration = Duration::from_mins(5);

/// The extension as the host last heard it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExtensionPresence {
    /// `None` from an extension too old to send it.
    pub extension_version: Option<String>,
    /// `None` from an extension too old to send it.
    pub browser: Option<ExtensionBrowser>,
    /// The protocol version of the hello. Another than `PROTOCOL_VERSION` means the host refused
    /// that extension.
    pub protocol: u32,
    pub last_seen_at: Timestamp,
}

/// The last hello the host stored, or `None` when the extension never reached this Mac.
///
/// # Errors
///
/// Returns the database error, or `CorruptExtensionHello` for a browser name this build does
/// not know.
pub fn extension_presence(outbox: &Outbox) -> Result<Option<ExtensionPresence>, OutboxError> {
    let Some(hello) = outbox.extension_hello()? else {
        return Ok(None);
    };
    let browser = hello
        .browser
        .as_deref()
        .map(ExtensionBrowser::from_str)
        .transpose()
        .map_err(|_| OutboxError::CorruptExtensionHello { field: "browser" })?;
    Ok(Some(ExtensionPresence {
        extension_version: hello.extension_version,
        browser,
        protocol: hello.protocol,
        last_seen_at: hello.seen_at,
    }))
}

/// When this port last told the outbox the extension is there.
#[derive(Debug, Clone, Copy)]
pub(crate) enum SeenNote {
    NotYet,
    At(Instant),
}

/// Stores a hello, at any protocol version: a refused extension is still one the user installed.
pub(crate) fn note_hello(
    outbox: &Outbox,
    protocol: u32,
    extension_version: Option<&str>,
    browser: Option<&str>,
) -> SeenNote {
    let hello = ExtensionHello {
        extension_version: extension_version.map(str::to_owned),
        browser: browser.map(|name| <&'static str>::from(known_browser(name)).to_owned()),
        protocol,
        seen_at: Timestamp::now(),
    };
    log_failed(outbox.note_extension_hello(&hello));
    SeenNote::At(Instant::now())
}

/// The stored browser for a name from the extension. A name this host lacks, such as one a newer
/// extension adds, is `chromium`: the field is for display, so it never costs the connection.
fn known_browser(name: &str) -> ExtensionBrowser {
    ExtensionBrowser::from_str(name).unwrap_or_else(|_| {
        tracing::info!(
            error.kind = "native_host.unknown_browser",
            "the extension named a browser this host lacks; stored as chromium"
        );
        ExtensionBrowser::Chromium
    })
}

/// Moves the last-seen time on once `SEEN_EVERY` has passed since the last note.
pub(crate) fn note_alive(outbox: &Outbox, last: SeenNote) -> SeenNote {
    match last {
        SeenNote::At(at) if at.elapsed() < SEEN_EVERY => last,
        SeenNote::At(_) | SeenNote::NotYet => {
            log_failed(outbox.note_extension_seen(Timestamp::now()));
            SeenNote::At(Instant::now())
        }
    }
}

fn log_failed(written: Result<(), OutboxError>) {
    if let Err(error) = written {
        tracing::warn!(
            error.kind = "native_host.presence_write_failed",
            exception.message = %error,
            "the extension's last hello was not stored"
        );
    }
}
