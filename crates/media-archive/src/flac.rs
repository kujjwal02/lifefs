//! A WAV stem as lossless FLAC and back, from mc `crates/pipeline/src/archive/flac.rs` at
//! 9ea7e3a. A stem is 16 kHz mono 16-bit PCM behind the stem writer's 44-byte header, so its
//! samples and their count rebuild the file byte for byte. Only a stem whose header is the one
//! the stem writer writes for its length is encoded; the caller sends any other file as it is.
//!
//! `flacenc` encodes and `claxon` decodes. Both are pure Rust, so neither side links libFLAC.
//! Every encode is decoded again and hashed before a byte leaves the Mac, so a codec fault
//! shows as a hash that differs, never as a wrong copy that counts as verified.
//!
//! Encoding streams frame by frame, so a long stem never sits in memory. The stream header is
//! written last, over a placeholder, once the frame sizes are known.

use std::fs::File;
use std::io::{BufReader, BufWriter, Read as _, Seek as _, SeekFrom, Write};
use std::path::{Path, PathBuf};

use flacenc::bitsink::ByteSink;
use flacenc::component::{BitRepr as _, StreamInfo};
use flacenc::error::Verify as _;
use flacenc::source::{Fill as _, FrameBuf};
use lifefs_core::Sha256Hex;
use md5::Md5;
use sha2::{Digest as _, Sha256};
use stem_writer::{OUTPUT_RATE_HZ, STEM_WAV_HEADER_BYTES, stem_wav_header};

use crate::checksum::LocalStamp;

const BYTES_PER_SAMPLE: usize = 2;
const BITS_PER_SAMPLE: usize = 16;
const CHANNEL_COUNT: usize = 1;
const STREAM_MARKER: &[u8; 4] = b"fLaC";
const STREAM_INFO_BYTES: usize = 34;
// The stream info is the last metadata block: type 0 with the last-block bit set.
const STREAM_INFO_BLOCK_HEADER: [u8; 4] = [0x80, 0x00, 0x00, 0x22];

#[derive(Debug, thiserror::Error)]
pub(crate) enum FlacError {
    #[error("could not read or write a file: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    /// The stem's header is not the one the stem writer writes for its length, so FLAC could
    /// not rebuild it byte for byte.
    #[error("the file is not a stem as the stem writer writes it")]
    NotAStem,
    /// The encoder refused the samples, or the decoder the stream.
    #[error("the FLAC codec failed: {message}")]
    Codec { message: String },
}

impl FlacError {
    /// The `error.kind` log value.
    pub(crate) const fn kind(&self) -> &'static str {
        match self {
            Self::Io { .. } => "archive.flac_io",
            Self::NotAStem => "archive.flac_not_a_stem",
            Self::Codec { .. } => "archive.flac_codec",
        }
    }
}

fn io_error(path: &Path) -> impl FnOnce(std::io::Error) -> FlacError + '_ {
    move |source| FlacError::Io {
        path: path.to_owned(),
        source,
    }
}

fn codec_error(error: impl std::fmt::Display) -> FlacError {
    FlacError::Codec {
        message: error.to_string(),
    }
}

/// The byte count of the stem's samples, after checking its header is the stem writer's.
fn stem_data_bytes(wav_path: &Path) -> Result<u32, FlacError> {
    let mut file = File::open(wav_path).map_err(io_error(wav_path))?;
    let file_bytes = file.metadata().map_err(io_error(wav_path))?.len();
    let data_bytes = file_bytes
        .checked_sub(u64::from(STEM_WAV_HEADER_BYTES))
        .and_then(|data_bytes| u32::try_from(data_bytes).ok())
        .filter(|data_bytes| data_bytes % 2 == 0)
        .ok_or(FlacError::NotAStem)?;
    let mut header = [0_u8; STEM_WAV_HEADER_BYTES as usize];
    file.read_exact(&mut header).map_err(io_error(wav_path))?;
    if header != stem_wav_header(data_bytes) {
        return Err(FlacError::NotAStem);
    }
    Ok(data_bytes)
}

/// Encodes the stem at `wav_path` into `flac_path`, replacing what is there, and syncs it.
///
/// # Errors
///
/// `NotAStem` for a file the stem writer did not write, `Codec` when the encoder refuses, and
/// `Io` when a file fails.
pub(crate) fn encode_stem(wav_path: &Path, flac_path: &Path) -> Result<(), FlacError> {
    let data_bytes = stem_data_bytes(wav_path)?;
    // Without the `par` feature the encoder runs on this thread alone.
    let config = flacenc::config::Encoder::default()
        .into_verified()
        .map_err(|(_, error)| codec_error(error))?;
    let block_samples = config.block_size;
    let total_samples = data_bytes as usize / BYTES_PER_SAMPLE;
    let mut stream_header =
        StreamInfo::new(OUTPUT_RATE_HZ as usize, CHANNEL_COUNT, BITS_PER_SAMPLE)
            .map_err(codec_error)?;
    stream_header
        .set_block_sizes(block_samples, block_samples)
        .map_err(codec_error)?;

    let mut wav = BufReader::new(File::open(wav_path).map_err(io_error(wav_path))?);
    wav.seek(SeekFrom::Start(u64::from(STEM_WAV_HEADER_BYTES)))
        .map_err(io_error(wav_path))?;
    let mut flac = BufWriter::new(File::create(flac_path).map_err(io_error(flac_path))?);
    flac.write_all(STREAM_MARKER)
        .and_then(|()| flac.write_all(&STREAM_INFO_BLOCK_HEADER))
        .and_then(|()| flac.write_all(&[0_u8; STREAM_INFO_BYTES]))
        .map_err(io_error(flac_path))?;

    let frames = write_frames(&mut wav, &mut flac, &config, &stream_header, total_samples)
        .map_err(|fault| match fault {
            FrameFault::Read(source) => io_error(wav_path)(source),
            FrameFault::Write(source) => io_error(flac_path)(source),
            FrameFault::Codec(error) => error,
        })?;

    // Zero frame sizes mean unknown, which a stem with no samples has.
    let (min_frame_bytes, max_frame_bytes) = frames.frame_bytes_range.unwrap_or((0, 0));
    stream_header
        .set_frame_sizes(min_frame_bytes, max_frame_bytes)
        .map_err(codec_error)?;
    stream_header.set_total_samples(total_samples);
    stream_header.set_md5_digest(&frames.sample_md5);
    let mut header_sink = ByteSink::new();
    stream_header.write(&mut header_sink).map_err(codec_error)?;
    let mut flac = flac
        .into_inner()
        .map_err(|error| io_error(flac_path)(error.into_error()))?;
    flac.seek(SeekFrom::Start(
        (STREAM_MARKER.len() + STREAM_INFO_BLOCK_HEADER.len()) as u64,
    ))
    .and_then(|_| flac.write_all(header_sink.as_slice()))
    .and_then(|()| flac.sync_all())
    .map_err(io_error(flac_path))
}

/// What the frames of one encode came to, for the stream header.
struct WrittenFrames {
    /// The smallest and largest frame; `None` for a stem with no samples.
    frame_bytes_range: Option<(usize, usize)>,
    sample_md5: [u8; 16],
}

/// Which side of an encode failed, so the caller names the right file.
enum FrameFault {
    Read(std::io::Error),
    Write(std::io::Error),
    Codec(FlacError),
}

fn frame_codec_error(error: impl std::fmt::Display) -> FrameFault {
    FrameFault::Codec(codec_error(error))
}

/// Reads `total_samples` samples from `wav` and writes them to `flac` as fixed-size frames.
fn write_frames(
    wav: &mut impl std::io::Read,
    flac: &mut impl Write,
    config: &flacenc::error::Verified<flacenc::config::Encoder>,
    stream_header: &StreamInfo,
    total_samples: usize,
) -> Result<WrittenFrames, FrameFault> {
    let block_samples = config.block_size;
    let mut frame_buf =
        FrameBuf::with_size(CHANNEL_COUNT, block_samples).map_err(frame_codec_error)?;
    let mut block = vec![0_u8; block_samples * BYTES_PER_SAMPLE];
    let mut sample_md5 = Md5::new();
    let mut frame_sink = ByteSink::new();
    let mut frame_bytes_range: Option<(usize, usize)> = None;
    let mut read_samples = 0_usize;
    let mut frame_number = 0_usize;
    while read_samples < total_samples {
        let samples = block_samples.min(total_samples - read_samples);
        let Some(block) = block.get_mut(..samples * BYTES_PER_SAMPLE) else {
            return Err(frame_codec_error("a block is larger than its buffer"));
        };
        wav.read_exact(block).map_err(FrameFault::Read)?;
        // FLAC's MD5 is of the samples as little-endian bytes, which for a 16-bit mono stem
        // is the WAV's data chunk.
        sample_md5.update(&*block);
        frame_buf
            .fill_le_bytes(block, BYTES_PER_SAMPLE)
            .map_err(frame_codec_error)?;
        let frame =
            flacenc::encode_fixed_size_frame(config, &frame_buf, frame_number, stream_header)
                .map_err(frame_codec_error)?;
        frame_sink.clear();
        frame.write(&mut frame_sink).map_err(frame_codec_error)?;
        let frame_bytes = frame_sink.as_slice().len();
        frame_bytes_range = Some(
            frame_bytes_range.map_or((frame_bytes, frame_bytes), |range| {
                (range.0.min(frame_bytes), range.1.max(frame_bytes))
            }),
        );
        flac.write_all(frame_sink.as_slice())
            .map_err(FrameFault::Write)?;
        read_samples += samples;
        frame_number += 1;
    }
    Ok(WrittenFrames {
        frame_bytes_range,
        sample_md5: sample_md5.finalize().into(),
    })
}

/// Decodes a stem's FLAC into `wav`, the stem writer's header first, and returns the size and
/// SHA-256 of the bytes written. `wav_path` names `wav` in an `Io` error.
///
/// # Errors
///
/// `Codec` for a FLAC that is not 16 kHz mono 16-bit, does not decode, or holds another sample
/// count than it says, and `Io` when `wav` fails.
pub(crate) fn decode_stem(
    flac_path: &Path,
    wav: &mut impl Write,
    wav_path: &Path,
) -> Result<LocalStamp, FlacError> {
    let mut reader = claxon::FlacReader::open(flac_path).map_err(codec_error)?;
    let stream_header = reader.streaminfo();
    if stream_header.sample_rate != OUTPUT_RATE_HZ
        || stream_header.channels != 1
        || stream_header.bits_per_sample != 16
    {
        return Err(codec_error(format_args!(
            "it is {} Hz, {} channels, {} bits; a stem is {OUTPUT_RATE_HZ} Hz, 1 channel, 16 bits",
            stream_header.sample_rate, stream_header.channels, stream_header.bits_per_sample
        )));
    }
    // FLAC writes a count of 0 as unknown, which is what an empty stem's FLAC says.
    let total_samples = match stream_header.samples {
        Some(total_samples) => total_samples,
        None => count_samples(flac_path)?,
    };
    let data_bytes = total_samples
        .checked_mul(BYTES_PER_SAMPLE as u64)
        .and_then(|bytes| u32::try_from(bytes).ok())
        .filter(|bytes| bytes.checked_add(STEM_WAV_HEADER_BYTES).is_some())
        .ok_or_else(|| codec_error(format_args!("{total_samples} samples do not fit a WAV")))?;
    let mut rebuilt_sha256 = Sha256::new();
    let header = stem_wav_header(data_bytes);
    rebuilt_sha256.update(header);
    wav.write_all(&header).map_err(io_error(wav_path))?;
    let mut decoded_samples = 0_u64;
    let mut frames = reader.blocks();
    let mut buffer = Vec::new();
    let mut sample_bytes = Vec::new();
    while let Some(block) = frames.read_next_or_eof(buffer).map_err(codec_error)? {
        sample_bytes.clear();
        for &sample in block.channel(0) {
            let sample = i16::try_from(sample)
                .map_err(|_| codec_error(format_args!("sample {sample} is not 16-bit")))?;
            sample_bytes.extend_from_slice(&sample.to_le_bytes());
        }
        rebuilt_sha256.update(&sample_bytes);
        wav.write_all(&sample_bytes).map_err(io_error(wav_path))?;
        decoded_samples += u64::from(block.duration());
        buffer = block.into_buffer();
    }
    if decoded_samples != total_samples {
        return Err(codec_error(format_args!(
            "it says {total_samples} samples and holds {decoded_samples}"
        )));
    }
    Ok(LocalStamp {
        bytes: u64::from(STEM_WAV_HEADER_BYTES) + u64::from(data_bytes),
        sha256: Sha256Hex::of_digest(&rebuilt_sha256.finalize().into()),
    })
}

/// The samples of a FLAC that does not count them, by decoding it.
fn count_samples(flac_path: &Path) -> Result<u64, FlacError> {
    let mut reader = claxon::FlacReader::open(flac_path).map_err(codec_error)?;
    let mut frames = reader.blocks();
    let mut buffer = Vec::new();
    let mut sample_count = 0_u64;
    while let Some(block) = frames.read_next_or_eof(buffer).map_err(codec_error)? {
        sample_count += u64::from(block.duration());
        buffer = block.into_buffer();
    }
    Ok(sample_count)
}

/// The size and SHA-256 of the WAV that the FLAC at `flac_path` decodes to. Nothing is written.
///
/// # Errors
///
/// As [`decode_stem`].
pub(crate) fn decoded_stamp(flac_path: &Path) -> Result<LocalStamp, FlacError> {
    decode_stem(flac_path, &mut std::io::sink(), flac_path)
}

/// Decodes the FLAC at `flac_path` into the file at `wav_path`, which the caller created, and
/// syncs it.
///
/// # Errors
///
/// As [`decode_stem`].
pub(crate) fn decode_stem_into(flac_path: &Path, wav_path: &Path) -> Result<LocalStamp, FlacError> {
    // No `create`: the caller made the file with `create_new`, so no other file is truncated.
    let wav = std::fs::OpenOptions::new()
        .write(true)
        .truncate(true)
        .open(wav_path)
        .map_err(io_error(wav_path))?;
    let mut wav = BufWriter::new(wav);
    let rebuilt = decode_stem(flac_path, &mut wav, wav_path)?;
    let wav = wav
        .into_inner()
        .map_err(|error| io_error(wav_path)(error.into_error()))?;
    wav.sync_all().map_err(io_error(wav_path))?;
    Ok(rebuilt)
}
