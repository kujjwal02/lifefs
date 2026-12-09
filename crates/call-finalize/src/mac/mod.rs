//! The macOS writer of `call.mp4`, through `AVFoundation`.

use cidre::ns;

mod frames;
mod mix_track;
mod mp4;
mod reader_start;
mod transcode;

pub(crate) use mp4::write_call_mp4;

/// An Objective-C exception as a message: its reason, or its name when it gives none.
fn exception_reason(exception: &ns::Exception) -> String {
    exception
        .reason()
        .map_or_else(|| exception.name().to_string(), |reason| reason.to_string())
}
