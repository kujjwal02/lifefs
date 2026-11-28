//! The zone the CLI shows times in: the server's `time_zone_in_effect`, read from the settings
//! row in the database (decision 127), never the machine's zone. Each time carries the zone label
//! `ShownZone` writes, such as `UTC+05:30`. Stored and queried times stay UTC.

use std::io::Write as _;

use lifefs_settings::{Settings, SettingsRepository as _, ShownZone};
use lifefs_store::Store;

use crate::registry::Context;

/// The server's zone, from the settings row `store` holds.
///
/// # Errors
///
/// A failed read, a settings document that does not parse, or a zone this build's zone database
/// lacks, named by its field.
pub(crate) async fn server_zone(store: &Store) -> anyhow::Result<ShownZone> {
    let settings = match store.settings_row().await? {
        Some(row) => Settings::parse(row.document)?,
        None => Settings::default(),
    };
    Ok(ShownZone::parse(
        "time_zone",
        settings.time_zone_in_effect(),
    )?)
}

/// The server's zone for a command that works without the database, such as `debug timeline`
/// while the server is down. Without a database it is UTC, said once on stderr: a time labelled
/// UTC is true, where the machine's zone could differ from the server's.
///
/// # Errors
///
/// A failed stderr write, a settings document that does not parse, or a zone this build's zone
/// database lacks.
pub(crate) async fn server_zone_or_utc(context: &Context) -> anyhow::Result<ShownZone> {
    match context.store().await {
        Ok(store) => server_zone(&store).await,
        Err(error) => {
            writeln!(
                std::io::stderr().lock(),
                "times are in UTC: the server's time_zone is unknown ({error:#})"
            )?;
            Ok(ShownZone::utc())
        }
    }
}
