//! Frames JSON for a live test. `frames encode` turns each stdin line into one frame on stdout.
//! `frames decode` turns the frames on stdin into one JSON line each on stdout.
#![allow(clippy::print_stdout)]

use std::io::{BufRead as _, stdin, stdout};

use lifefs_native_host::frames::{Frame, FrameFlow, read_frame, write_frame};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    match std::env::args().nth(1).as_deref() {
        Some("encode") => {
            let mut out = stdout().lock();
            for line in stdin().lock().lines() {
                write_frame(&mut out, FrameFlow::FromExtension, line?.as_bytes())?;
            }
            Ok(())
        }
        Some("decode") => {
            let mut input = stdin().lock();
            while let Some(frame) = read_frame(&mut input, FrameFlow::ToExtension)? {
                match frame {
                    Frame::Read(bytes) => println!("{}", String::from_utf8(bytes)?),
                    Frame::Oversized { length_bytes } => {
                        return Err(format!("a {length_bytes} byte frame is over the limit").into());
                    }
                }
            }
            Ok(())
        }
        Some(_) | None => Err("usage: frames encode|decode".into()),
    }
}
