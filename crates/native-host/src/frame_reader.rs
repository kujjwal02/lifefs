//! The thread that reads the port, so the serving loop stays free to send a stop request while the
//! extension is silent. It reads each frame's `type` once and drops tab video when the queue is
//! full.

use std::io::{self, Read};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, TrySendError};

use crate::frames::{Frame, FrameFlow, read_frame};

/// Frames that may wait between the reading thread and the serving loop: about 96 s of video, as
/// mc's tab video sink. A fuller queue means the disk or the outbox stalls. The reading thread
/// then drops the newest video fragment, as mc does, and waits for room for any other frame:
/// events are acked only after storage, so none is lost.
const FRAME_QUEUE_DEPTH: usize = 48;

#[derive(serde::Deserialize)]
pub(crate) struct Envelope {
    #[serde(rename = "type")]
    pub(crate) kind: String,
}

/// A frame with its `type` read once, by the reading thread, so the serving loop does not parse a
/// base64 video body again.
pub(crate) struct ReadFrame {
    pub(crate) bytes: Vec<u8>,
    pub(crate) envelope: Result<Envelope, serde_json::Error>,
}

/// One frame of the port as the serving loop takes it.
pub(crate) enum PortFrame {
    Message(ReadFrame),
    /// A frame over the size limit, already read and dropped. The serving loop logs it; nothing
    /// answers it, so the worker's copy times out and the frames behind it still go.
    Oversized {
        length_bytes: u64,
    },
}

pub(crate) type QueuedFrame = io::Result<Option<PortFrame>>;

/// Starts the reading thread. It ends with the process, which is the host's whole life. Returns
/// the queue and the count of fragments the full queue dropped.
pub(crate) fn spawn<R: Read + Send + 'static>(
    from_extension: R,
) -> (Receiver<QueuedFrame>, Arc<AtomicU64>) {
    let (frames, incoming) = mpsc::sync_channel(FRAME_QUEUE_DEPTH);
    let queue_drops = Arc::new(AtomicU64::new(0));
    let reader_drops = Arc::clone(&queue_drops);
    std::thread::spawn(move || {
        let mut from_extension = from_extension;
        loop {
            let frame = read_frame(&mut from_extension, FrameFlow::FromExtension).map(|read| {
                read.map(|frame| match frame {
                    Frame::Read(bytes) => PortFrame::Message(ReadFrame {
                        envelope: serde_json::from_slice(&bytes),
                        bytes,
                    }),
                    Frame::Oversized { length_bytes } => PortFrame::Oversized { length_bytes },
                })
            });
            let is_last = !matches!(frame, Ok(Some(_)));
            let is_sent = if is_droppable_video(&frame) {
                // A full queue drops the fragment; only a closed one ends the thread.
                match frames.try_send(frame) {
                    Err(TrySendError::Full(_)) => {
                        reader_drops.fetch_add(1, Ordering::Relaxed);
                        true
                    }
                    Err(TrySendError::Disconnected(_)) => false,
                    Ok(()) => true,
                }
            } else {
                frames.send(frame).is_ok()
            };
            if !is_sent || is_last {
                return;
            }
        }
    });
    (incoming, queue_drops)
}

/// Whether the frame is a video fragment: the host sends no answer for one, and a lost one costs
/// two seconds of video.
fn is_droppable_video(frame: &QueuedFrame) -> bool {
    let Ok(Some(PortFrame::Message(read))) = frame else {
        return false;
    };
    read.envelope
        .as_ref()
        .is_ok_and(|envelope| envelope.kind == "video_fragment")
}

/// Logs and clears the fragments the full queue dropped since the last call, so one burst gives
/// one line. The reading thread cannot log: it runs while the serving loop may be stalled.
pub(crate) fn log_queue_drops(queue_drops: &AtomicU64) {
    let fragments_dropped = queue_drops.swap(0, Ordering::Relaxed);
    if fragments_dropped > 0 {
        tracing::warn!(
            error.kind = "native_host.video_fragments_dropped",
            video.fragments_dropped = fragments_dropped,
            "the frame queue was full and dropped tab video fragments"
        );
    }
}
