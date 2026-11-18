//! The observation builder and the sink a pull writes into.

use jiff::Timestamp;
use serde::Serialize;

/// The store's limit on `external_id` and `stream_key`.
const MAX_KEY_CHARS: usize = 512;

/// One immutable fact from a source, checked at entry. The runner adds the `SourceKind`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceObservation {
    external_id: String,
    stream_key: String,
    observed_at: Timestamp,
    raw: Vec<u8>,
}

/// An observation the store would refuse. Names the field, never the value.
#[derive(Debug, thiserror::Error)]
pub enum InvalidObservation {
    #[error("{field} is empty")]
    EmptyKey { field: &'static str },
    #[error("{field} is longer than {MAX_KEY_CHARS} characters")]
    LongKey { field: &'static str },
    #[error("the observation body does not encode as JSON: {0}")]
    Body(#[from] serde_json::Error),
}

impl SourceObservation {
    /// Encodes `body` once. The content hash covers these bytes, so the same record pulled again
    /// is a no-op and a changed one under the same `external_id` is a recorded conflict.
    ///
    /// # Errors
    /// [`InvalidObservation`] for an empty or over-long key, or a body that does not encode.
    pub fn new(
        external_id: String,
        stream_key: String,
        observed_at: Timestamp,
        body: &impl Serialize,
    ) -> Result<Self, InvalidObservation> {
        check_key(&external_id, "external_id")?;
        check_key(&stream_key, "stream_key")?;
        let raw = serde_json::to_vec(body)?;
        Ok(Self {
            external_id,
            stream_key,
            observed_at,
            raw,
        })
    }

    /// Unique within the source. A changed record needs a new one, such as `<id>@<version>`.
    #[must_use]
    pub fn external_id(&self) -> &str {
        &self.external_id
    }

    /// The record the observation is a version of, such as one calendar event.
    #[must_use]
    pub fn stream_key(&self) -> &str {
        &self.stream_key
    }

    #[must_use]
    pub fn observed_at(&self) -> Timestamp {
        self.observed_at
    }

    /// The JSON bytes the content hash covers.
    #[must_use]
    pub fn raw(&self) -> &[u8] {
        &self.raw
    }
}

fn check_key(key: &str, field: &'static str) -> Result<(), InvalidObservation> {
    if key.is_empty() {
        return Err(InvalidObservation::EmptyKey { field });
    }
    if key.chars().count() > MAX_KEY_CHARS {
        return Err(InvalidObservation::LongKey { field });
    }
    Ok(())
}

/// Where a pull puts what it read. The runner writes the contents after the pull returns,
/// failed pulls included.
#[derive(Debug, Default)]
pub struct ObservationSink {
    observations: Vec<SourceObservation>,
}

impl ObservationSink {
    pub fn push(&mut self, observation: SourceObservation) {
        self.observations.push(observation);
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.observations.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.observations.is_empty()
    }

    pub(crate) fn drain(&mut self) -> std::vec::Drain<'_, SourceObservation> {
        self.observations.drain(..)
    }
}
