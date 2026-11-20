//! The check a restored database must pass: its latest applied migration and its set of `public`
//! tables equal the live database's. A count of tables would pass a restore that stopped early
//! or a dump of another database.

use std::collections::BTreeSet;

use sqlx::{ConnectOptions as _, Connection as _, PgConnection};

use crate::connection::PgTarget;
use crate::scratch::ScratchDatabase;

/// How a restored schema differs from the live one. Names no table: the names are schema, not
/// content, but the count says enough to act on.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub(crate) enum SchemaMismatch {
    #[error("the {0} database could not be read")]
    Unreadable(&'static str),
    #[error("the restored database is at migration {restored:?}, the live one at {live:?}")]
    Migration {
        restored: Option<i64>,
        live: Option<i64>,
    },
    #[error("the restored database lacks {missing} of the live public tables and has {extra} more")]
    Tables { missing: usize, extra: usize },
}

#[derive(Debug, PartialEq, Eq)]
struct SchemaFacts {
    latest_migration: Option<i64>,
    tables: BTreeSet<String>,
}

async fn schema_facts(connection: &mut PgConnection) -> Result<SchemaFacts, sqlx::Error> {
    let latest_migration: Option<i64> =
        sqlx::query_scalar("SELECT max(version) FROM _sqlx_migrations WHERE success")
            .fetch_one(&mut *connection)
            .await?;
    let tables: Vec<String> = sqlx::query_scalar(
        "SELECT table_name::text FROM information_schema.tables
         WHERE table_schema = 'public' AND table_type = 'BASE TABLE'",
    )
    .fetch_all(&mut *connection)
    .await?;
    Ok(SchemaFacts {
        latest_migration,
        tables: tables.into_iter().collect(),
    })
}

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
    if restored.latest_migration != live.latest_migration {
        return Err(SchemaMismatch::Migration {
            restored: restored.latest_migration,
            live: live.latest_migration,
        });
    }
    if restored.tables != live.tables {
        return Err(SchemaMismatch::Tables {
            missing: live.tables.difference(&restored.tables).count(),
            extra: restored.tables.difference(&live.tables).count(),
        });
    }
    Ok(())
}
