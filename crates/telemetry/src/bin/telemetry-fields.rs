//! Prints the field registry as JSON for `scripts/check-log-fields.ts` and code generators.

use std::io::Write;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut stdout = std::io::stdout().lock();
    serde_json::to_writer_pretty(&mut stdout, lifefs_telemetry::fields())?;
    writeln!(stdout)?;
    Ok(())
}
