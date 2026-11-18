//! Live check of the mc import into Postgres: migrates, imports a backup twice, and prints both
//! reports with their run times. The second run must add 0.
//!
//! Usage: `import_mc_live <backup dir> <secrets key file> [--recent <n>]` with `DATABASE_URL`
//! set. `--recent <n>` imports the n most recent meetings only. Creates the key file when it does
//! not exist. Prints counts, kind names and times only.

use std::io::Write as _;
use std::path::PathBuf;
use std::time::Instant;

use anyhow::{Context as _, bail};
use lifefs_import_mc::{MeetingSelection, Verdict, import_mc};
use lifefs_settings::{SecretKey, SettingsService};
use lifefs_store::Store;
use lifefs_store_import_mc::McImportSink;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let mut arguments = std::env::args_os().skip(1);
    let usage = "usage: import_mc_live <backup dir> <secrets key file> [--recent <n>]";
    let dir: PathBuf = arguments.next().context(usage)?.into();
    let key_file: PathBuf = arguments.next().context(usage)?.into();
    let selection = selection(arguments, usage)?;
    let database_url = std::env::var("DATABASE_URL").context("DATABASE_URL")?;
    let mut stdout = std::io::stdout().lock();
    if !key_file.exists() {
        SecretKey::create_file(&key_file)?;
        writeln!(stdout, "created the secrets key file")?;
    }
    let store = Store::connect(&database_url).await?;
    store.migrate().await?;
    let settings = SettingsService::new(store.clone(), SecretKey::load(&key_file)?);
    let mut sink = McImportSink::new(&store, &settings);
    for run in 1..=2 {
        let started = Instant::now();
        let report = import_mc(&dir, selection, &mut sink).await?;
        let elapsed = started.elapsed();
        writeln!(
            stdout,
            "== run {run}\n{report}\nadded in run {run}: {}\nrun {run} took {:.1} s\n",
            report.added_total(),
            elapsed.as_secs_f64()
        )?;
        if report.verdict == Verdict::Fail {
            bail!("run {run} failed its verdict");
        }
        if run == 2 && report.added_total() != 0 {
            bail!("run 2 added {} records", report.added_total());
        }
    }
    Ok(())
}

fn selection(
    mut arguments: impl Iterator<Item = std::ffi::OsString>,
    usage: &'static str,
) -> anyhow::Result<MeetingSelection> {
    let Some(flag) = arguments.next() else {
        return Ok(MeetingSelection::All);
    };
    if flag != "--recent" {
        bail!(usage);
    }
    let count = arguments
        .next()
        .and_then(|count| count.to_str()?.parse().ok())
        .context("--recent takes a count above 0")?;
    Ok(MeetingSelection::Recent(count))
}
