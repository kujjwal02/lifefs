//! Writes the TypeScript types of the port messages. Usage:
//! `cargo run -p lifefs-native-host --example export_types -- <folder>`.

use std::path::PathBuf;

use lifefs_native_host::message::{Appearance, CallStatusState, ExtensionMessage, HostMessage};
use ts_rs::{Config, TS as _};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let folder = PathBuf::from(
        std::env::args()
            .nth(1)
            .ok_or("usage: export_types <folder>")?,
    );
    let config = Config::new().with_out_dir(folder);
    ExtensionMessage::export_all(&config)?;
    HostMessage::export_all(&config)?;
    Appearance::export_all(&config)?;
    CallStatusState::export_all(&config)?;
    Ok(())
}
