//! The one interface between the importer and the store.

use std::future::Future;

use crate::records::KeyedRecord;

/// What writing one record did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WriteOutcome {
    /// No record had this key. It is stored now.
    Inserted,
    /// A record with this key and the same content digest exists. Nothing changed.
    Unchanged,
    /// A record with this key exists with another digest. The stored record stays; the sink
    /// keeps the offered digest for review. Never an overwrite.
    Conflict,
}

/// Where imported records go. The store implements it over Postgres; the live example over a
/// map. Each record carries its key and content digest.
pub trait ImportSink {
    type Error: std::error::Error + Send + Sync + 'static;

    /// Writes a batch: every record of one source file, or one kind of derived record. Returns
    /// one outcome per record, in batch order. A batch may be written in one transaction; an
    /// error means none of its outcomes are known, and a re-run repeats it safely.
    fn write_batch(
        &mut self,
        batch: &[KeyedRecord],
    ) -> impl Future<Output = Result<Vec<WriteOutcome>, Self::Error>> + Send;
}
