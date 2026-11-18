use jiff::Timestamp;
use lifefs_core::{ClosedSet, SourceKind};

use crate::digest::Sha256Digest;

/// One immutable observation, stored raw. Meet and huddle lines are not parsed (decision 30);
/// the importer reads only the envelope time.
pub struct ObservationRecord {
    pub source_kind: SourceKind,
    /// Meet and huddle: `<log stem>:<line no>`, line numbers from 1. mc-legacy:
    /// `<mc row id>/calendar-match`.
    pub external_id: String,
    /// The call the observation belongs to: the log stem, which is also the call folder name.
    pub stream_key: String,
    /// Meet `received_at`, huddle `seen_at`, or the mc row's `created_at`. UTC.
    pub observed_at: Timestamp,
    /// The exact line or file text, without the line's newline.
    pub raw: String,
    /// SHA-256 of `raw`.
    pub content_sha256: Sha256Digest,
}

impl ObservationRecord {
    #[must_use]
    pub fn new(
        source_kind: SourceKind,
        external_id: String,
        stream_key: String,
        observed_at: Timestamp,
        raw: String,
    ) -> Self {
        let content_sha256 = Sha256Digest::of(raw.as_bytes());
        Self {
            source_kind,
            external_id,
            stream_key,
            observed_at,
            raw,
            content_sha256,
        }
    }

    /// One instance per source kind for now, so the instance id is the kind name.
    #[must_use]
    pub fn source_id(&self) -> &'static str {
        self.source_kind.as_str()
    }
}
