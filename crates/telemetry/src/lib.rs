//! Telemetry for every lifefs process.
//!
//! The field registry is the only list of keys a log record may carry. Each key has a class,
//! and the class decides where the value may go. See `docs/telemetry.md`.

mod registry;

pub use registry::{FieldClass, FieldSpec, KeyCheck, check_key, fields, lookup};
