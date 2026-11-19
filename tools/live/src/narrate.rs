//! Evidence lines on stdout. Each line starts with the UTC time and the seconds since the kit
//! started, so a handoff can quote timings and match them against stored UTC times.

use std::fmt::Display;
use std::io::Write as _;
use std::sync::OnceLock;
use std::time::Instant;

use jiff::Timestamp;

static STARTED: OnceLock<Instant> = OnceLock::new();

/// Starts the clock that `say` measures from. Later calls keep the first start.
pub fn start_clock() {
    let _started = STARTED.get_or_init(Instant::now);
}

/// Prints one evidence line. A line never holds a token, a config value or content.
pub fn say(line: impl Display) {
    let elapsed_s = STARTED.get_or_init(Instant::now).elapsed().as_secs();
    let now = Timestamp::now().strftime("%H:%M:%SZ");
    // A closed stdout leaves nobody to read the evidence, so the write error has no use.
    let _written = writeln!(std::io::stdout().lock(), "{now} t={elapsed_s:>4}s {line}");
}
