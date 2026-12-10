//! The echo canceller and noise suppressor over one segment's stems, 10 ms at a time, so a long
//! call never sits in memory whole. `aec3` is a Rust port of WebRTC's AEC3. The remote stem is
//! its render input: what the speakers played. The mic stem is its capture input. Both start on
//! the same host clock instant, so the canceller only has to find the room's delay, about 60 ms
//! on built-in speakers.
//!
//! The stems are read as `mix` reads them: the file length, not the header, counts the samples,
//! so the clean stem has exactly the sample count every stem reader sees in the raw one.

use std::fs::File;
use std::io::{BufReader, BufWriter, Read as _, Seek as _, SeekFrom, Write as _};
use std::path::{Path, PathBuf};

use aec3::audio_processing::ns::{NsConfig, SuppressionLevel};
use aec3::nodes::audio::AudioFormat;
use aec3::pipelines::linear;
use stem_writer::{OUTPUT_RATE_HZ, STEM_WAV_HEADER_BYTES, stem_wav_header};

use crate::FinalizeError;

const BYTES_PER_SAMPLE: u64 = 2;

/// Full scale of a 16-bit sample. Reading and writing use the same scale, so a sample the
/// canceller leaves alone comes back as it was.
const FULL_SCALE: f32 = 32_768.0;

/// The far end for one segment.
pub(super) enum RenderInput {
    Silent,
    /// The remote stem, whose first sample comes `lead_samples` after the mic's first sample.
    RemoteStem {
        file: PathBuf,
        lead_samples: i64,
    },
}

/// Writes the clean copy of the mic stem `mic` to `clean`, as a stem WAV with the same sample
/// count. The noise suppressor delays its output by 96 samples (6 ms), so a file position
/// means the same instant in both to within 6 ms.
pub(super) fn write_clean_mic(
    mic: &Path,
    render: &RenderInput,
    clean: &Path,
) -> Result<(), FinalizeError> {
    let format = AudioFormat::ten_ms(OUTPUT_RATE_HZ, 1);
    let mut pipeline = linear::builder(format, format)
        // The stems are aligned on the host clock, so the search starts at no delay.
        .initial_delay_ms(0)
        .noise_suppression_config(NsConfig {
            target_level: SuppressionLevel::K21dB,
            analyze_linear_aec_output_when_available: false,
        })
        // Automatic gain stays off (decision 150).
        .enable_gain_controller2(false)
        .build()
        .map_err(canceller_error(clean))?;
    let frame_samples = format.sample_count();
    let mut capture = StemSamples::open(mic, 0)?;
    let mut far_end = match render {
        RenderInput::Silent => FarEnd::Silent,
        RenderInput::RemoteStem { file, lead_samples } => FarEnd::Stem {
            lead_left: u64::try_from(*lead_samples).unwrap_or(0),
            samples: StemSamples::open(file, (*lead_samples).min(0).unsigned_abs())?,
        },
    };
    let mut writer = CleanWriter::create(clean, capture.remaining)?;
    let mut render_frame = vec![0.0_f32; frame_samples];
    let mut capture_frame = vec![0.0_f32; frame_samples];
    let mut processed = vec![0.0_f32; frame_samples];
    while capture.remaining > 0 {
        far_end.fill(&mut render_frame)?;
        pipeline
            .handle_render_frame(&render_frame)
            .map_err(canceller_error(clean))?;
        let valid = capture.fill(&mut capture_frame)?;
        // Until its first output the pipeline fills `processed` with silence, which the clean
        // stem keeps, so it stays as long as the mic stem.
        pipeline
            .process_capture_frame(&capture_frame, &mut processed)
            .map_err(canceller_error(clean))?;
        writer.write(processed.get(..valid).unwrap_or_default())?;
    }
    writer.finish()
}

/// A stem's samples from a start position, read past the stem's header.
struct StemSamples<'a> {
    path: &'a Path,
    reader: BufReader<File>,
    remaining: u64,
    bytes: Vec<u8>,
}

impl<'a> StemSamples<'a> {
    fn open(path: &'a Path, skipped: u64) -> Result<Self, FinalizeError> {
        let mut file = File::open(path).map_err(io_error(path))?;
        let on_disk = file
            .metadata()
            .map_err(io_error(path))?
            .len()
            .saturating_sub(u64::from(STEM_WAV_HEADER_BYTES))
            / BYTES_PER_SAMPLE;
        let skipped = skipped.min(on_disk);
        file.seek(SeekFrom::Start(
            u64::from(STEM_WAV_HEADER_BYTES) + skipped * BYTES_PER_SAMPLE,
        ))
        .map_err(io_error(path))?;
        Ok(Self {
            path,
            reader: BufReader::new(file),
            remaining: on_disk - skipped,
            bytes: Vec::new(),
        })
    }

    /// Fills `frame` with the next samples, silence past the end, and returns how many came
    /// from the file.
    fn fill(&mut self, frame: &mut [f32]) -> Result<usize, FinalizeError> {
        let count = usize::try_from(self.remaining)
            .unwrap_or(usize::MAX)
            .min(frame.len());
        self.bytes.resize(count * 2, 0);
        self.reader
            .read_exact(&mut self.bytes)
            .map_err(io_error(self.path))?;
        let (pairs, _) = self.bytes.as_chunks::<2>();
        for (sample, pair) in frame.iter_mut().zip(pairs) {
            *sample = f32::from(i16::from_le_bytes(*pair)) / FULL_SCALE;
        }
        frame.get_mut(count..).unwrap_or_default().fill(0.0);
        self.remaining -= count as u64;
        Ok(count)
    }
}

/// The render side: silence, or the remote stem after `lead_left` samples of silence.
enum FarEnd<'a> {
    Silent,
    Stem {
        lead_left: u64,
        samples: StemSamples<'a>,
    },
}

impl FarEnd<'_> {
    fn fill(&mut self, frame: &mut [f32]) -> Result<(), FinalizeError> {
        match self {
            Self::Silent => frame.fill(0.0),
            Self::Stem { lead_left, samples } => {
                let lead = usize::try_from(*lead_left)
                    .unwrap_or(usize::MAX)
                    .min(frame.len());
                let (silence, heard) = frame.split_at_mut(lead);
                silence.fill(0.0);
                *lead_left -= lead as u64;
                samples.fill(heard)?;
            }
        }
        Ok(())
    }
}

/// The clean stem, written with the stem writer's header so every stem reader reads it.
struct CleanWriter<'a> {
    path: &'a Path,
    writer: BufWriter<File>,
}

impl<'a> CleanWriter<'a> {
    fn create(path: &'a Path, sample_count: u64) -> Result<Self, FinalizeError> {
        let data_bytes =
            u32::try_from(sample_count * BYTES_PER_SAMPLE).map_err(|_| FinalizeError::Io {
                path: path.to_owned(),
                source: std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "the mic stem is too long for a WAV header",
                ),
            })?;
        let mut writer = BufWriter::new(File::create(path).map_err(io_error(path))?);
        writer
            .write_all(&stem_wav_header(data_bytes))
            .map_err(io_error(path))?;
        Ok(Self { path, writer })
    }

    fn write(&mut self, samples: &[f32]) -> Result<(), FinalizeError> {
        for sample in samples {
            #[expect(
                clippy::cast_possible_truncation,
                reason = "clamped to the 16-bit range first"
            )]
            let value = (sample * FULL_SCALE)
                .round()
                .clamp(f32::from(i16::MIN), f32::from(i16::MAX)) as i16;
            self.writer
                .write_all(&value.to_le_bytes())
                .map_err(io_error(self.path))?;
        }
        Ok(())
    }

    fn finish(self) -> Result<(), FinalizeError> {
        let file = self
            .writer
            .into_inner()
            .map_err(|error| io_error(self.path)(error.into_error()))?;
        file.sync_all().map_err(io_error(self.path))
    }
}

fn io_error(path: &Path) -> impl FnOnce(std::io::Error) -> FinalizeError + '_ {
    move |source| FinalizeError::Io {
        path: path.to_owned(),
        source,
    }
}

fn canceller_error(path: &Path) -> impl FnOnce(aec3::graph::GraphError) -> FinalizeError + '_ {
    move |error| FinalizeError::CleanMic {
        path: path.to_owned(),
        message: error.to_string(),
    }
}
