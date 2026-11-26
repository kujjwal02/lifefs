//! A file or process failure by name, for a log line. `io::ErrorKind`'s Display text holds spaces,
//! and `error.type` is a code.

use std::io::ErrorKind;

/// The kinds a file write or a process start gives. std adds kinds over time, and some exist only
/// on nightly, so a match could not name them all: every other kind is `other`.
const NAMED_KINDS: &[(ErrorKind, &str)] = &[
    (ErrorKind::NotFound, "not_found"),
    (ErrorKind::PermissionDenied, "permission_denied"),
    (ErrorKind::AlreadyExists, "already_exists"),
    (ErrorKind::NotADirectory, "not_a_directory"),
    (ErrorKind::IsADirectory, "is_a_directory"),
    (ErrorKind::ReadOnlyFilesystem, "read_only_filesystem"),
    (ErrorKind::StorageFull, "storage_full"),
    (ErrorKind::QuotaExceeded, "quota_exceeded"),
    (ErrorKind::FileTooLarge, "file_too_large"),
    (ErrorKind::InvalidFilename, "invalid_filename"),
    (ErrorKind::ResourceBusy, "resource_busy"),
    (ErrorKind::ExecutableFileBusy, "executable_file_busy"),
    (ErrorKind::Interrupted, "interrupted"),
    (ErrorKind::TimedOut, "timed_out"),
    (ErrorKind::Unsupported, "unsupported"),
    (ErrorKind::InvalidInput, "invalid_input"),
    (ErrorKind::InvalidData, "invalid_data"),
    (ErrorKind::WriteZero, "write_zero"),
    (ErrorKind::BrokenPipe, "broken_pipe"),
    (ErrorKind::OutOfMemory, "out_of_memory"),
];

/// The snake-case code of `kind`.
#[must_use]
pub fn io_failure(kind: ErrorKind) -> &'static str {
    NAMED_KINDS
        .iter()
        .find_map(|(named, code)| (*named == kind).then_some(*code))
        .unwrap_or("other")
}
