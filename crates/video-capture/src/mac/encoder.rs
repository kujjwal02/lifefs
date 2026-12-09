//! `VideoToolbox` in hardware, with the settings spike 3c.1 checked: HEVC Main, real time, no
//! frame reordering, open GOP off, BT.709, 700 kbps at 1280x720, with one-second bursts capped at
//! 2x. Other sizes scale that rate by pixel count; the spike measured only 1280x720.
//! The caller forces each keyframe, so fragments cut on time. When the readback shows no hardware
//! HEVC encoder, or open GOP still on, the session falls back to H.264 High.
//!
//! Unsafe code: `EncodedFrame` moves a compressed sample buffer to the writer's thread, and
//! `FlushedSession` moves the session to the thread that flushes it.
#![allow(unsafe_code)]

mod session;

use std::sync::{Arc, mpsc};
use std::time::Duration;

use cidre::{arc, cf, cm, cv, os, vt};

use crate::VideoCodec;
use crate::mac::stream::{CapturedFrame, OutputSize, host_cm_time};

/// The bit rate spike 3c.1 settled on for 1280x720, kept per pixel so a larger frame keeps the
/// same detail.
const REFERENCE_BIT_RATE_BPS: f64 = 700_000.0;
const REFERENCE_PIXELS: f64 = 1280.0 * 720.0;
/// A small window still pays for a keyframe every 2 s, which a per-pixel rate would starve.
const MIN_BIT_RATE_BPS: f64 = 250_000.0;

/// The average bit rate for frames of `size`.
#[expect(
    clippy::cast_possible_truncation,
    reason = "a 4096x4096 frame needs under 13 Mbps, far below i32::MAX"
)]
fn average_bit_rate_bps(size: OutputSize) -> i32 {
    let pixels = f64::from(size.width_px) * f64::from(size.height_px);
    (REFERENCE_BIT_RATE_BPS * pixels / REFERENCE_PIXELS)
        .max(MIN_BIT_RATE_BPS)
        .round() as i32
}

pub struct EncodedFrame {
    sample: arc::R<cm::SampleBuf>,
    pub host_time_ns: u64,
    pub is_keyframe: bool,
}

// SAFETY: a finished compressed sample buffer is immutable, so any thread may read it.
unsafe impl Send for EncodedFrame {}

impl EncodedFrame {
    #[must_use]
    pub fn sample(&self) -> &cm::SampleBuf {
        &self.sample
    }
}

pub enum EncoderOutput {
    Frame(EncodedFrame),
    /// The encoder dropped the frame or failed on it.
    Dropped {
        status: i32,
    },
}

pub type EncoderSink = Arc<dyn Fn(EncoderOutput) + Send + Sync>;

#[derive(Debug, thiserror::Error)]
pub enum EncoderError {
    #[error("could not create the {codec} session at {width}x{height}: {status}")]
    Create {
        codec: VideoCodec,
        width: u32,
        height: u32,
        status: i32,
    },
    #[error("could not set {property}: {status}")]
    Property { property: &'static str, status: i32 },
    #[error("could not encode a frame: {status}")]
    Encode { status: i32 },
    #[error("the frame holds no picture")]
    NoPicture,
    #[error("the flush took over {limit_ms} ms; the frames still in the encoder are lost")]
    FlushTimedOut { limit_ms: u128 },
    #[error("could not start the flush thread: {message}")]
    FlushNotStarted { message: String },
}

/// The session, sent to the thread that waits for its flush.
struct FlushedSession(arc::R<vt::CompressionSession>);

// SAFETY: VideoToolbox lets any thread call a compression session's functions.
unsafe impl Send for FlushedSession {}

/// How frames reach the encoder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EncoderPace {
    /// Live capture: `VideoToolbox` drops a frame rather than fall behind.
    RealTime,
    /// From a file: the encode call waits instead, so no frame is lost.
    Offline,
}

/// What the session reports about itself after setup.
#[derive(Debug, Clone)]
pub struct EncoderReadback {
    pub codec: VideoCodec,
    pub is_hardware: Option<bool>,
    pub is_open_gop_allowed: Option<bool>,
    pub encoder_id: Option<String>,
}

// The log calls live apart because each `tracing` macro counts toward `new`'s complexity limit.
fn log_hevc_unsuitable(readback: &EncoderReadback) {
    tracing::warn!(
        video.is_hardware = readback.is_hardware,
        video.is_open_gop_allowed = readback.is_open_gop_allowed,
        "video.hevc_unsuitable"
    );
}

fn log_hevc_unavailable(error: &EncoderError) {
    tracing::warn!(exception.message = %error, "video.hevc_unavailable");
}

pub struct Encoder {
    session: arc::R<vt::CompressionSession>,
    pub size: OutputSize,
    pub readback: EncoderReadback,
    force_keyframe: arc::R<cf::Dictionary>,
    sink: EncoderSink,
}

impl Encoder {
    /// HEVC when the hardware encoder takes the settings, else H.264.
    ///
    /// # Errors
    ///
    /// Fails when neither codec gives a session.
    pub fn new(size: OutputSize, sink: EncoderSink) -> Result<Self, EncoderError> {
        match Self::with_codec(
            VideoCodec::Hevc,
            size,
            EncoderPace::RealTime,
            Arc::clone(&sink),
        ) {
            Ok(encoder)
                if encoder.readback.is_hardware != Some(false)
                    && encoder.readback.is_open_gop_allowed != Some(true) =>
            {
                return Ok(encoder);
            }
            Ok(encoder) => log_hevc_unsuitable(&encoder.readback),
            Err(error) => log_hevc_unavailable(&error),
        }
        Self::with_codec(VideoCodec::H264, size, EncoderPace::RealTime, sink)
    }

    /// A session for `codec` alone, with the same settings as the capture's.
    ///
    /// # Errors
    ///
    /// Fails when `VideoToolbox` gives no hardware session for the codec, or refuses a setting.
    pub fn with_codec(
        codec: VideoCodec,
        size: OutputSize,
        pace: EncoderPace,
        sink: EncoderSink,
    ) -> Result<Self, EncoderError> {
        let (session, readback) = session::create(codec, size, pace)?;
        let force_keyframe = cf::Dictionary::with_keys_values(
            &[vt::compression::properties::frame_keys::force_key_frame()],
            &[cf::Boolean::value_true()],
        )
        .ok_or(EncoderError::Property {
            property: "ForceKeyFrame",
            status: -1,
        })?;
        tracing::info!(
            video.codec = %codec,
            video.width_px = size.width_px,
            video.height_px = size.height_px,
            video.is_hardware = readback.is_hardware,
            video.is_open_gop_allowed = readback.is_open_gop_allowed,
            video.encoder_id = readback.encoder_id.as_deref(),
            "video.encoder_ready"
        );
        Ok(Self {
            session,
            size,
            readback,
            force_keyframe,
            sink,
        })
    }

    /// Encodes the frame's picture at `host_time_ns`, which differs from the frame's own time
    /// for a repeat. The output goes to the sink.
    ///
    /// # Errors
    ///
    /// Fails when `VideoToolbox` refuses the frame.
    pub fn encode(
        &mut self,
        frame: &CapturedFrame,
        host_time_ns: u64,
        is_keyframe_forced: bool,
    ) -> Result<(), EncoderError> {
        let Some(image) = frame.image() else {
            return Err(EncoderError::NoPicture);
        };
        self.encode_image(image, host_time_ns, is_keyframe_forced)
    }

    /// The session's own buffers, already in the layout the encoder reads without a copy.
    #[must_use]
    pub fn pixel_buf_pool(&self) -> Option<&cv::PixelBufPool> {
        self.session.pixel_buf_pool()
    }

    /// Encodes one picture at `host_time_ns`. The output goes to the sink.
    ///
    /// # Errors
    ///
    /// Fails when `VideoToolbox` refuses the frame.
    pub fn encode_image(
        &mut self,
        image: &cv::ImageBuf,
        host_time_ns: u64,
        is_keyframe_forced: bool,
    ) -> Result<(), EncoderError> {
        let sink = Arc::clone(&self.sink);
        let properties = is_keyframe_forced.then_some(self.force_keyframe.as_ref());
        self.session
            .enc_frame_with_output_handler(
                image,
                host_cm_time(host_time_ns),
                cm::Time::new(1, crate::mac::FRAMES_PER_SECOND),
                properties,
                std::ptr::null_mut(),
                move |status: os::Status,
                      flags: vt::EncodeInfoFlags,
                      sample: Option<&cm::SampleBuf>| {
                    let output = match sample {
                        Some(sample)
                            if status.is_ok()
                                && flags.0 & vt::EncodeInfoFlags::FRAME_DROPPED.0 == 0 =>
                        {
                            EncoderOutput::Frame(EncodedFrame {
                                sample: sample.retained(),
                                host_time_ns,
                                is_keyframe: sample.is_key_frame(),
                            })
                        }
                        Some(_) | None => EncoderOutput::Dropped { status: status.0 },
                    };
                    sink(output);
                },
            )
            .map_err(|status| EncoderError::Encode {
                status: status.0.into(),
            })
    }

    /// Hands over every frame still in the encoder, waiting at most `limit`. The flush runs on
    /// its own thread because `VideoToolbox` gives it no timeout, and a hung encoder must not
    /// hold the segment's close past the app's stop limit.
    ///
    /// # Errors
    ///
    /// Fails when the flush takes longer. The thread keeps the session alive until it returns.
    pub fn flush(&self, limit: Duration) -> Result<(), EncoderError> {
        let session = FlushedSession(self.session.retained());
        let (done, outcome) = mpsc::sync_channel(1);
        std::thread::Builder::new()
            .name("encoder-flush".to_owned())
            .spawn(move || {
                let session = session;
                if let Err(status) = session.0.complete_all() {
                    tracing::warn!(video.status = status.0, "video.encoder_flush_failed");
                }
                let _unheard = done.try_send(());
            })
            .map_err(|error| EncoderError::FlushNotStarted {
                message: error.to_string(),
            })?;
        match outcome.recv_timeout(limit) {
            // A flush thread that died answered nothing more to wait for.
            Ok(()) | Err(mpsc::RecvTimeoutError::Disconnected) => Ok(()),
            Err(mpsc::RecvTimeoutError::Timeout) => Err(EncoderError::FlushTimedOut {
                limit_ms: limit.as_millis(),
            }),
        }
    }
}

impl Drop for Encoder {
    fn drop(&mut self) {
        self.session.invalidate();
    }
}
