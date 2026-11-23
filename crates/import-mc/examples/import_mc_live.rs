//! Live check before the store exists: imports an mc backup twice into an in-memory sink keyed
//! by record key, and prints both reports. The second pass must add 0.
//!
//! Usage: `cargo run -p lifefs-import-mc --example import_mc_live -- <backup dir>`.
//! Prints counts, schema names and file names only.

use std::collections::HashMap;
use std::convert::Infallible;
use std::io::Write as _;
use std::path::PathBuf;

use anyhow::{Context as _, bail};
use lifefs_import_mc::records::{KeyedRecord, RecordKey, SettingsRecord};
use lifefs_import_mc::{
    ImportSink, MeetingSelection, SettingsMerge, Sha256Digest, Verdict, WriteOutcome, import_mc,
};

/// Keyed by `(source_id, external_id)` for observations and `(kind, natural id)` otherwise.
#[derive(Default)]
struct MemorySink {
    digests: HashMap<RecordKey, Sha256Digest>,
}

impl ImportSink for MemorySink {
    type Error = Infallible;

    fn write_batch(
        &mut self,
        batch: &[KeyedRecord],
    ) -> impl Future<Output = Result<Vec<WriteOutcome>, Infallible>> + Send {
        let outcomes = batch
            .iter()
            .map(|record| match self.digests.get(record.key()) {
                None => {
                    self.digests
                        .insert(record.key().clone(), record.content_sha256());
                    WriteOutcome::Inserted
                }
                Some(stored) if *stored == record.content_sha256() => WriteOutcome::Unchanged,
                Some(_) => WriteOutcome::Conflict,
            })
            .collect();
        std::future::ready(Ok(outcomes))
    }

    /// The map holds no settings, so nothing is filled or kept.
    fn write_settings(
        &mut self,
        _settings: &SettingsRecord,
    ) -> impl Future<Output = Result<SettingsMerge, Infallible>> + Send {
        std::future::ready(Ok(SettingsMerge::default()))
    }
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let dir: PathBuf = std::env::args_os()
        .nth(1)
        .context("usage: import_mc_live <backup dir>")?
        .into();
    let mut sink = MemorySink::default();
    let mut stdout = std::io::stdout().lock();
    for pass in 1..=2 {
        let report = import_mc(&dir, MeetingSelection::All, &mut sink).await?;
        writeln!(
            stdout,
            "== pass {pass}\n{report}\nadded in pass {pass}: {}\n",
            report.added_total()
        )?;
        if report.verdict == Verdict::Fail {
            bail!("pass {pass} failed its verdict");
        }
        if pass == 2 && report.added_total() != 0 {
            bail!("pass 2 added {} records", report.added_total());
        }
    }
    writeln!(stdout, "records held: {}", sink.digests.len())?;
    Ok(())
}
