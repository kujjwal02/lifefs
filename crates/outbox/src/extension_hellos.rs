//! The extension's last hello, as the host heard it. The host is the only process that hears the
//! extension, so it writes the row; the desktop reads it to show whether the extension reaches
//! the app. The outbox stores the browser name as given and never reads it.

use jiff::Timestamp;
use rusqlite::{OptionalExtension as _, params};

use crate::{Outbox, OutboxError};

/// The longest extension version stored. A real one is under 20 bytes.
const MAX_EXTENSION_VERSION_BYTES: usize = 64;

/// One hello: what the extension said about itself and when the host last heard from it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExtensionHello {
    pub extension_version: Option<String>,
    pub browser: Option<String>,
    pub protocol: u32,
    pub seen_at: Timestamp,
}

impl Outbox {
    /// Replaces the stored hello with `hello`. An extension version over 64 bytes is not stored,
    /// since Settings shows it and the extension sets it.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub fn note_extension_hello(&self, hello: &ExtensionHello) -> Result<(), OutboxError> {
        let extension_version = hello
            .extension_version
            .as_deref()
            .filter(|version| version.len() <= MAX_EXTENSION_VERSION_BYTES);
        self.write(|transaction| {
            transaction.execute(
                "INSERT INTO extension_hellos (id, extension_version, browser, protocol, seen_at_ms)
                 VALUES (1, ?1, ?2, ?3, ?4)
                 ON CONFLICT (id) DO UPDATE SET extension_version = excluded.extension_version,
                     browser = excluded.browser, protocol = excluded.protocol,
                     seen_at_ms = excluded.seen_at_ms",
                params![
                    extension_version,
                    hello.browser,
                    hello.protocol,
                    hello.seen_at.as_millisecond()
                ],
            )?;
            Ok(())
        })
    }

    /// Moves the stored hello's last-seen time to `at`: the port that said it is still open.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub fn note_extension_seen(&self, at: Timestamp) -> Result<(), OutboxError> {
        self.write(|transaction| {
            transaction.execute(
                "UPDATE extension_hellos SET seen_at_ms = MAX(seen_at_ms, ?1) WHERE id = 1",
                params![at.as_millisecond()],
            )?;
            Ok(())
        })
    }

    /// The last hello, or `None` when the extension never reached this Mac's host.
    ///
    /// # Errors
    ///
    /// Returns the database error, or `CorruptExtensionHello` for a row this build cannot read.
    pub fn extension_hello(&self) -> Result<Option<ExtensionHello>, OutboxError> {
        let row = self.read(|transaction| {
            Ok(transaction
                .query_row(
                    "SELECT extension_version, browser, protocol, seen_at_ms
                     FROM extension_hellos WHERE id = 1",
                    [],
                    |row| {
                        Ok((
                            row.get::<_, Option<String>>(0)?,
                            row.get::<_, Option<String>>(1)?,
                            row.get::<_, i64>(2)?,
                            row.get::<_, i64>(3)?,
                        ))
                    },
                )
                .optional()?)
        })?;
        row.map(|(extension_version, browser, protocol, seen_at_ms)| {
            Ok(ExtensionHello {
                extension_version,
                browser,
                protocol: u32::try_from(protocol)
                    .map_err(|_| OutboxError::CorruptExtensionHello { field: "protocol" })?,
                seen_at: Timestamp::from_millisecond(seen_at_ms).map_err(|_| {
                    OutboxError::CorruptExtensionHello {
                        field: "seen_at_ms",
                    }
                })?,
            })
        })
        .transpose()
    }
}
