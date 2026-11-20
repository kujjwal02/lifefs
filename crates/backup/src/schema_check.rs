//! The check a restored database must pass. Its latest applied migration must be one the live
//! database also applied. When it is the live database's latest, the sets of `public` tables
//! must be equal. When the live database has migrated since the dump, the table sets may
//! differ, and the restore must hold tables. A count of tables alone would pass a restore that
//! stopped early or a dump of another database.

use std::collections::BTreeSet;
use std::time::Duration;

use sqlx::{ConnectOptions as _, Connection as _, PgConnection};

use crate::connection::PgTarget;
use crate::scratch::ScratchDatabase;

/// How a restored schema differs from the live one. Names no table: the names are schema, not
/// content, but the count says enough to act on.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub(crate) enum SchemaMismatch {
    #[error("the {0} database could not be read")]
    Unreadable(&'static str),
    #[error(
        "the restored database is at migration {restored:?}, which the live one (at {live:?}) never applied"
    )]
    Migration {
        restored: Option<i64>,
        live: Option<i64>,
    },
    #[error("the restored database lacks {missing} of the live public tables and has {extra} more")]
    Tables { missing: usize, extra: usize },
    #[error("the restored database holds no tables")]
    NoTables,
}

#[derive(Debug, PartialEq, Eq)]
struct SchemaFacts {
    migrations: BTreeSet<i64>,
    tables: BTreeSet<String>,
}

impl SchemaFacts {
    fn latest_migration(&self) -> Option<i64> {
        self.migrations.last().copied()
    }
}

async fn schema_facts(connection: &mut PgConnection) -> Result<SchemaFacts, sqlx::Error> {
    let migrations: Vec<i64> =
        sqlx::query_scalar("SELECT version FROM _sqlx_migrations WHERE success")
            .fetch_all(&mut *connection)
            .await?;
    let tables: Vec<String> = sqlx::query_scalar(
        "SELECT table_name::text FROM information_schema.tables
         WHERE table_schema = 'public' AND table_type = 'BASE TABLE'",
    )
    .fetch_all(&mut *connection)
    .await?;
    Ok(SchemaFacts {
        migrations: migrations.into_iter().collect(),
        tables: tables.into_iter().collect(),
    })
}

/// A connect and two catalog reads; a server that takes longer is stuck, not slow.
const READ_FACTS_TIMEOUT: Duration = Duration::from_secs(60);

/// Reads the facts of one database and closes the connection, since `dropdb` refuses a database
/// that still has a session.
async fn read_facts(
    target: &PgTarget,
    scratch: Option<&ScratchDatabase>,
) -> Result<SchemaFacts, SchemaMismatch> {
    let which = if scratch.is_some() {
        "restored"
    } else {
        "live"
    };
    tokio::time::timeout(READ_FACTS_TIMEOUT, read_facts_now(target, scratch, which))
        .await
        .map_err(|_| SchemaMismatch::Unreadable(which))?
}

async fn read_facts_now(
    target: &PgTarget,
    scratch: Option<&ScratchDatabase>,
    which: &'static str,
) -> Result<SchemaFacts, SchemaMismatch> {
    let unreadable = |_: sqlx::Error| SchemaMismatch::Unreadable(which);
    let mut connection = target
        .connect_options(scratch)
        .map_err(unreadable)?
        .connect()
        .await
        .map_err(unreadable)?;
    let facts = schema_facts(&mut connection).await;
    let closed = connection.close().await;
    let facts = facts.map_err(unreadable)?;
    closed.map_err(unreadable)?;
    Ok(facts)
}

pub(crate) async fn check_restored(
    target: &PgTarget,
    scratch: &ScratchDatabase,
) -> Result<(), SchemaMismatch> {
    let restored = read_facts(target, Some(scratch)).await?;
    let live = read_facts(target, None).await?;
    let restored_latest = restored.latest_migration();
    let live_latest = live.latest_migration();
    let is_known = restored_latest.is_some_and(|version| live.migrations.contains(&version));
    if !is_known {
        return Err(SchemaMismatch::Migration {
            restored: restored_latest,
            live: live_latest,
        });
    }
    if restored_latest == live_latest && restored.tables != live.tables {
        return Err(SchemaMismatch::Tables {
            missing: live.tables.difference(&restored.tables).count(),
            extra: restored.tables.difference(&live.tables).count(),
        });
    }
    if restored.tables.is_empty() {
        return Err(SchemaMismatch::NoTables);
    }
    Ok(())
}
