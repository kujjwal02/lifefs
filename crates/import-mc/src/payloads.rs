//! mc's `payloads/` folder holds input lifefs does not import (decision 41). A full import counts
//! its files as skipped legacy input, so the found counts still cover every `counts.json` path.

use std::path::Path;

use crate::error::ImportError;
use crate::files;
use crate::sink::ImportSink;
use crate::writer::Writer;

pub(crate) async fn count_payloads<S: ImportSink>(
    writer: &mut Writer<'_, S>,
    data_dir: &Path,
) -> Result<(), ImportError> {
    let names = files::file_names_ending(&data_dir.join("payloads"), ".json").await?;
    writer
        .report
        .count("skipped_legacy.payload_files", names.len() as u64);
    Ok(())
}
