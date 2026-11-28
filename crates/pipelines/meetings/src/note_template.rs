//! The template a render starts with: the owner's file when it is there and readable, else the
//! built-in one (decision 116). The file is read at each render, so an edit takes effect at the
//! next note with no restart. Its text never reaches the log.

use lifefs_projector::{NoteTemplate, owner_template_path, read_owner_template};

pub(crate) fn owner_or_built_in() -> NoteTemplate {
    let Some(path) = owner_template_path() else {
        return NoteTemplate::BuiltIn;
    };
    read_owner_template(&path).unwrap_or_else(|_unreadable| {
        tracing::warn!(
            pipeline.outcome = "owner_template_unreadable",
            "the owner's note template could not be read; the note uses the built-in template"
        );
        NoteTemplate::BuiltIn
    })
}

pub(crate) fn log_fallback() {
    tracing::warn!(
        pipeline.outcome = "owner_template_failed",
        "the owner's note template failed; the note uses the built-in template"
    );
}
