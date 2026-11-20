//! The scratch database a verification restores into, and the one rule for dropping it.
//!
//! Dropping a database is the only step in this crate that can lose data. Three facts keep it
//! on scratch databases: a name is generated here, or read from `pg_database` and accepted only
//! in the generated shape; no caller, request or stored row supplies one; and
//! [`ScratchDatabase::droppable_name`] checks the name again right before `dropdb` runs, so a
//! later change that builds the value another way still cannot reach the live database.

use uuid::Uuid;

/// Every scratch database name starts with this. No other lifefs database does.
pub(crate) const SCRATCH_PREFIX: &str = "lifefs_backup_verify_";

/// Hex characters of a simple UUID.
const SCRATCH_SUFFIX_CHARS: usize = 32;

/// The name of a database this crate created for one verification.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ScratchDatabase(String);

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub(crate) enum DropRefused {
    #[error("the database name lacks the scratch prefix")]
    NotScratchName,
    #[error("the database name equals the configured database")]
    ConfiguredDatabase,
}

impl ScratchDatabase {
    pub(crate) fn generate() -> Self {
        Self(format!("{SCRATCH_PREFIX}{}", Uuid::new_v4().simple()))
    }

    /// A database the server lists with the scratch prefix: a verification that died left it.
    pub(crate) fn listed(name: String, configured_database: &str) -> Result<Self, DropRefused> {
        droppable(&name, configured_database)?;
        Ok(Self(name))
    }

    pub(crate) fn as_str(&self) -> &str {
        &self.0
    }

    /// The name `dropdb` may receive, or the reason it may not.
    pub(crate) fn droppable_name(&self, configured_database: &str) -> Result<&str, DropRefused> {
        droppable(&self.0, configured_database)
    }
}

fn droppable<'name>(
    name: &'name str,
    configured_database: &str,
) -> Result<&'name str, DropRefused> {
    // Checked first and alone: a configured database named like a scratch one must still survive.
    if name == configured_database {
        return Err(DropRefused::ConfiguredDatabase);
    }
    let Some(suffix) = name.strip_prefix(SCRATCH_PREFIX) else {
        return Err(DropRefused::NotScratchName);
    };
    let is_generated_suffix = suffix.len() == SCRATCH_SUFFIX_CHARS
        && suffix
            .chars()
            .all(|character| character.is_ascii_digit() || ('a'..='f').contains(&character));
    if !is_generated_suffix {
        return Err(DropRefused::NotScratchName);
    }
    Ok(name)
}
