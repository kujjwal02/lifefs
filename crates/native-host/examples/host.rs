//! The host without Chrome: reads frames on stdin, writes frames on stdout. Point
//! `LIFEFS_DATA_DIR` at a scratch folder. Pair it with the `frames` example.

use std::process::ExitCode;

fn main() -> ExitCode {
    lifefs_native_host::run()
}
