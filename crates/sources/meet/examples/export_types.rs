//! Writes the TypeScript types of the Meet call events. Usage:
//! `cargo run -p lifefs-source-meet --example export_types -- <folder>`.

use std::path::PathBuf;

use lifefs_source_meet::CallEvent;
use ts_rs::{Config, TS as _};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let folder = PathBuf::from(
        std::env::args()
            .nth(1)
            .ok_or("usage: export_types <folder>")?,
    );
    CallEvent::export_all(&Config::new().with_out_dir(folder))?;
    Ok(())
}
