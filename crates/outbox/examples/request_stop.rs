//! Writes one stop request, as the desktop does when the user presses Stop in the tray.
//! Usage: `cargo run -p lifefs-outbox --example request_stop -- <outbox.sqlite> <session_id>`.

use std::path::PathBuf;

use lifefs_outbox::Outbox;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut arguments = std::env::args().skip(1);
    let path = PathBuf::from(
        arguments
            .next()
            .ok_or("usage: request_stop <outbox.sqlite> <session_id>")?,
    );
    let session_id = arguments.next().ok_or("missing <session_id>")?;
    Outbox::open(&path)?.request_stop(&session_id)?;
    Ok(())
}
