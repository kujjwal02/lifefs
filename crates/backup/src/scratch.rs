//! The scratch database a verification restores into, and the one rule for dropping it.
//!
//! Dropping a database is the only step in this crate that can lose data. Three facts keep it
//! on scratch databases: a name is generated here, or read from `pg_database` and accepted only
//! in the generated shape; no caller, request or stored row supplies one; and
//! [`ScratchDatabase::droppable_name`] checks the name again right before `dropdb` runs, so a
//! later change that builds the value another way still cannot reach the live database.
//!
//! A name carries the oid of the database it copies. Two lifefs databases on one server each
//! hold their own backup lock, so a sweep drops only the scratch databases of its own database.

use uuid::Uuid;

/// Every scratch database name starts with this. No other lifefs database does.
pub(crate) const SCRATCH_PREFIX: &str = "lifefs_backup_verify_";

/// Random hex characters after the oid. With the prefix and a 10-digit oid the name stays under
/// Postgres's 63-byte limit.
const SCRATCH_SUFFIX_CHARS: usize = 24;

/// Hex characters of the names an earlier version made, with no oid. Only an old binary makes
/// them, so the sweep drops them too.
const UNOWNED_SUFFIX_CHARS: usize = 32;

/// The configured database: the one a scratch database must never be, and the one whose
/// scratch databases a sweep may drop.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ScratchOwner {
    database: String,
    oid: u32,
}

/// The name of a database this crate created for one verification.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ScratchDatabase(String);

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub(crate) enum DropRefused {
    #[error("the database name lacks the scratch shape of this database")]
    NotScratchName,
    #[error("the database name equals the configured database")]
    ConfiguredDatabase,
}

impl ScratchOwner {
    pub(crate) const fn new(database: String, oid: u32) -> Self {
        Self { database, oid }
    }
}

impl ScratchDatabase {
    pub(crate) fn generate(owner: &ScratchOwner) -> Self {
        let random = Uuid::new_v4().simple().to_string();
        let suffix = random.get(..SCRATCH_SUFFIX_CHARS).unwrap_or(&random);
        Self(format!("{SCRATCH_PREFIX}{}_{suffix}", owner.oid))
    }

    /// A database the server lists with the scratch prefix: a verification that died left it.
    pub(crate) fn listed(name: String, owner: &ScratchOwner) -> Result<Self, DropRefused> {
        droppable(&name, owner)?;
        Ok(Self(name))
    }

    pub(crate) fn as_str(&self) -> &str {
        &self.0
    }

    /// The name `dropdb` may receive, or the reason it may not.
    pub(crate) fn droppable_name(&self, owner: &ScratchOwner) -> Result<&str, DropRefused> {
        droppable(&self.0, owner)
    }
}

fn is_lower_hex(text: &str, length: usize) -> bool {
    text.len() == length
        && text
            .chars()
            .all(|character| character.is_ascii_digit() || ('a'..='f').contains(&character))
}

fn droppable<'name>(name: &'name str, owner: &ScratchOwner) -> Result<&'name str, DropRefused> {
    // Checked first and alone: a configured database named like a scratch one must still survive.
    if name == owner.database {
        return Err(DropRefused::ConfiguredDatabase);
    }
    let Some(suffix) = name.strip_prefix(SCRATCH_PREFIX) else {
        return Err(DropRefused::NotScratchName);
    };
    let is_owned = suffix
        .strip_prefix(&format!("{}_", owner.oid))
        .is_some_and(|random| is_lower_hex(random, SCRATCH_SUFFIX_CHARS));
    if is_owned || is_lower_hex(suffix, UNOWNED_SUFFIX_CHARS) {
        Ok(name)
    } else {
        Err(DropRefused::NotScratchName)
    }
}
