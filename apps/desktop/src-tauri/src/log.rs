//! One-call log lines for a failure that has only a closed `error.kind` code. Each `tracing`
//! macro counts heavily toward clippy's complexity score, so call sites use these instead.

pub fn debug(kind: &'static str, what: &str) {
    tracing::debug!(error.kind = kind, "{what}");
}

pub fn warn(kind: &'static str, what: &str) {
    tracing::warn!(error.kind = kind, "{what}");
}

pub fn error(kind: &'static str, what: &str) {
    tracing::error!(error.kind = kind, "{what}");
}
