//! The reasons a release pass keeps every fragment of a folder. The server shows them
//! (decision 128), so the closed type lives in `lifefs-core`.

pub use lifefs_core::FragmentsKept;

/// The reason's name, for the `media.fragments_kept` log field.
pub(super) fn kept_name(reason: FragmentsKept) -> &'static str {
    reason.into()
}
