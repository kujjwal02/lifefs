// Adapted from meeting-capture's `crates/native-host` (MIT), itself adapted from Anarlog's
// `chrome-native-host` (MIT, 6fd155a). Copyright notices are in the repository LICENSE.
//! Native messaging frames: a 32-bit length in the machine's byte order, then that many bytes of
//! UTF-8 JSON.

use std::io::{self, Read, Write};

/// Which way a frame travels, which sets its size limit.
#[derive(Debug, Clone, Copy)]
pub enum FrameFlow {
    /// From the extension to the host.
    FromExtension,
    /// From the host to the extension. Chrome takes at most 1 MB from a host.
    ToExtension,
}

impl FrameFlow {
    /// The largest frame accepted this way.
    #[must_use]
    pub const fn max_bytes(self) -> usize {
        match self {
            Self::FromExtension => 8 * 1024 * 1024,
            Self::ToExtension => 1024 * 1024,
        }
    }
}

/// Reads one frame. Returns `None` when the stream ends between frames.
///
/// # Errors
///
/// Returns the read error, `UnexpectedEof` for a stream that ends inside a frame, and
/// `InvalidData` for a frame over `flow`'s limit.
pub fn read_frame<R: Read>(reader: &mut R, flow: FrameFlow) -> io::Result<Option<Vec<u8>>> {
    let mut length_bytes = [0u8; 4];
    let mut filled = 0;
    while filled < length_bytes.len() {
        let read = reader.read(length_bytes.get_mut(filled..).unwrap_or_default())?;
        if read == 0 {
            return if filled == 0 {
                Ok(None)
            } else {
                Err(io::ErrorKind::UnexpectedEof.into())
            };
        }
        filled += read;
    }
    let length = usize::try_from(u32::from_ne_bytes(length_bytes)).map_err(io::Error::other)?;
    let max_bytes = flow.max_bytes();
    if length > max_bytes {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("frame of {length} bytes is over the {max_bytes} byte limit"),
        ));
    }
    let mut frame = vec![0u8; length];
    reader.read_exact(&mut frame)?;
    Ok(Some(frame))
}

/// Writes one frame and flushes it.
///
/// # Errors
///
/// Returns the write error, and `InvalidData` for a frame over `flow`'s limit.
pub fn write_frame<W: Write>(writer: &mut W, flow: FrameFlow, frame: &[u8]) -> io::Result<()> {
    let max_bytes = flow.max_bytes();
    if frame.len() > max_bytes {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "frame of {} bytes is over the {max_bytes} byte limit",
                frame.len()
            ),
        ));
    }
    let length = u32::try_from(frame.len()).map_err(io::Error::other)?;
    writer.write_all(&length.to_ne_bytes())?;
    writer.write_all(frame)?;
    writer.flush()
}
