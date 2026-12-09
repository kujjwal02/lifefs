//! What the layers dropped since the process started. A drop never logs, since the line that
//! says so could be dropped too; the counts go on each recorder dump's first line instead.

use std::sync::atomic::{AtomicU64, Ordering};

use serde::Serialize;

/// Why a field or a line was dropped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Dropped {
    /// A key the registry does not hold.
    UnknownField,
    /// A key that names a token, secret, key or authorization.
    SecretField,
    /// A field past the 64th on one line.
    FieldOverCap,
    /// A line over 16 KiB, replaced by a short line that says so.
    LineOverSizeCap,
    /// A line that would take the service's log files past 1 GB.
    LineOverDiskCap,
    /// A line the detector tap could not take: its channel was full or its reader gone.
    TapLine,
}

static UNKNOWN_FIELDS: AtomicU64 = AtomicU64::new(0);
static SECRET_FIELDS: AtomicU64 = AtomicU64::new(0);
static FIELDS_OVER_CAP: AtomicU64 = AtomicU64::new(0);
static LINES_OVER_SIZE_CAP: AtomicU64 = AtomicU64::new(0);
static LINES_OVER_DISK_CAP: AtomicU64 = AtomicU64::new(0);
static TAP_LINES: AtomicU64 = AtomicU64::new(0);

impl Dropped {
    fn counter(self) -> &'static AtomicU64 {
        match self {
            Self::UnknownField => &UNKNOWN_FIELDS,
            Self::SecretField => &SECRET_FIELDS,
            Self::FieldOverCap => &FIELDS_OVER_CAP,
            Self::LineOverSizeCap => &LINES_OVER_SIZE_CAP,
            Self::LineOverDiskCap => &LINES_OVER_DISK_CAP,
            Self::TapLine => &TAP_LINES,
        }
    }
}

pub(crate) fn count(dropped: Dropped) {
    dropped.counter().fetch_add(1, Ordering::Relaxed);
}

/// Drops since the process started, by reason.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct DropCounts {
    pub unknown_fields: u64,
    pub secret_fields: u64,
    pub fields_over_cap: u64,
    pub lines_over_size_cap: u64,
    pub lines_over_disk_cap: u64,
    pub tap_lines: u64,
}

#[must_use]
pub fn drop_counts() -> DropCounts {
    let read = |dropped: Dropped| dropped.counter().load(Ordering::Relaxed);
    DropCounts {
        unknown_fields: read(Dropped::UnknownField),
        secret_fields: read(Dropped::SecretField),
        fields_over_cap: read(Dropped::FieldOverCap),
        lines_over_size_cap: read(Dropped::LineOverSizeCap),
        lines_over_disk_cap: read(Dropped::LineOverDiskCap),
        tap_lines: read(Dropped::TapLine),
    }
}
