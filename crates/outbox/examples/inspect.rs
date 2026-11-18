//! Prints the outbox row counts by state. It never reads a body.
//! Usage: `cargo run -p lifefs-outbox --example inspect -- <outbox.sqlite>`.
#![allow(clippy::print_stdout)]

use std::path::PathBuf;

use lifefs_outbox::Outbox;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let path = PathBuf::from(
        std::env::args()
            .nth(1)
            .ok_or("usage: inspect <outbox.sqlite>")?,
    );
    let outbox = Outbox::open(&path)?;
    for state in ["pending", "sending", "sent", "rejected"] {
        println!("{state}={}", outbox.count_in_state(state)?);
    }
    Ok(())
}
