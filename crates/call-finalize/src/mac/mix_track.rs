//! The stem mix as the writer's audio track: 16-bit PCM blocks in timeline order, which
//! `AVFoundation` encodes to AAC.
//!
//! Unsafe code: `CoreMedia` builds a sample buffer from raw timing and size arrays.
#![allow(unsafe_code)]

use std::path::Path;

use cidre::{arc, av, cat, cm, ns, os};

use crate::mix::StemMix;
use crate::plan::{CallTimeline, MIX_RATE_HZ, mix_samples_to_ns};
use crate::{FinalizeError, MIX_BIT_RATE_BPS};

/// Half a second of mix per sample buffer.
const MIX_BLOCK_SAMPLES: usize = MIX_RATE_HZ as usize / 2;

/// The mix, read block by block up to the timeline's end.
pub(super) struct MixTrack {
    mix: StemMix,
    format: arc::R<cm::AudioFormatDesc>,
    block: Vec<i16>,
    next_sample: u64,
    end_sample: u64,
}

impl MixTrack {
    /// Opens the timeline's stems. `output` names the file in errors.
    pub(super) fn open(timeline: &CallTimeline, output: &Path) -> Result<Self, FinalizeError> {
        let mix = StemMix::open(&timeline.stems)?;
        let format = pcm_format().map_err(|status| FinalizeError::Mp4Write {
            path: output.to_owned(),
            message: format!("PCM format: {status:?}"),
        })?;
        let end_sample = timeline
            .length_ns
            .div_ceil(1_000_000_000 / u64::from(MIX_RATE_HZ));
        Ok(Self {
            mix,
            format,
            block: vec![0_i16; MIX_BLOCK_SAMPLES],
            next_sample: 0,
            end_sample,
        })
    }

    pub(super) fn is_done(&self) -> bool {
        self.next_sample >= self.end_sample
    }

    /// Where the next block plays, from the timeline start.
    pub(super) fn next_ns(&self) -> u64 {
        mix_samples_to_ns(self.next_sample)
    }

    /// The next block as a sample buffer: half a second, or what is left.
    pub(super) fn next_block(
        &mut self,
        output: &Path,
    ) -> Result<arc::R<cm::SampleBuf>, FinalizeError> {
        let count = usize::try_from(self.end_sample - self.next_sample)
            .unwrap_or(MIX_BLOCK_SAMPLES)
            .min(MIX_BLOCK_SAMPLES);
        // `count` is at most `MIX_BLOCK_SAMPLES`, the block's length; a shorter block would play
        // as a silent gap, so it fails the run.
        let short_block = || FinalizeError::Mp4Write {
            path: output.to_owned(),
            message: "the mix block is shorter than the samples left".to_owned(),
        };
        let block = self.block.get_mut(..count).ok_or_else(short_block)?;
        self.mix.read_block(self.next_sample, block)?;
        let block = self.block.get(..count).ok_or_else(short_block)?;
        let sample = pcm_sample(&self.format, block, self.next_sample).map_err(|message| {
            FinalizeError::Mp4Write {
                path: output.to_owned(),
                message: format!("PCM sample buffer: {message}"),
            }
        })?;
        self.next_sample += count as u64;
        Ok(sample)
    }
}

/// The mix as the writer receives it: 16 kHz mono signed 16-bit, packed.
fn pcm_format() -> os::Result<arc::R<cm::AudioFormatDesc>> {
    let flags = cat::audio::FormatFlags(
        cat::audio::FormatFlags::IS_SIGNED_INTEGER.0 | cat::audio::FormatFlags::IS_PACKED.0,
    );
    cm::AudioFormatDesc::with_asbd(&cat::audio::StreamBasicDesc {
        sample_rate: f64::from(MIX_RATE_HZ),
        format: cat::audio::Format::LINEAR_PCM,
        format_flags: flags,
        bytes_per_packet: 2,
        frames_per_packet: 1,
        bytes_per_frame: 2,
        channels_per_frame: 1,
        bits_per_channel: 16,
        reserved: 0,
    })
}

fn pcm_sample(
    format: &cm::AudioFormatDesc,
    samples: &[i16],
    start_sample: u64,
) -> Result<arc::R<cm::SampleBuf>, String> {
    let status_error = |status: os::Error| format!("{status:?}");
    let mut block = cm::BlockBuf::with_mem_block(samples.len() * 2).map_err(status_error)?;
    let bytes_out = block.as_mut_slice().map_err(status_error)?;
    for (bytes, sample) in bytes_out.as_chunks_mut::<2>().0.iter_mut().zip(samples) {
        *bytes = sample.to_le_bytes();
    }
    let timing = cm::SampleTimingInfo {
        duration: cm::Time::new(1, i32::try_from(MIX_RATE_HZ).unwrap_or(i32::MAX)),
        pts: cm::Time::new(
            i64::try_from(start_sample).unwrap_or(i64::MAX),
            i32::try_from(MIX_RATE_HZ).unwrap_or(i32::MAX),
        ),
        dts: cm::Time::invalid(),
    };
    let sample_size_bytes = 2_usize;
    let mut sample = None;
    unsafe {
        cm::SampleBuf::create_in(
            None,
            Some(&block),
            true,
            None,
            std::ptr::null(),
            Some(format),
            isize::try_from(samples.len()).unwrap_or(isize::MAX),
            1,
            &raw const timing,
            1,
            &raw const sample_size_bytes,
            &raw mut sample,
        )
        .map_err(status_error)?;
    }
    sample.ok_or_else(|| "CoreMedia returned no sample buffer".to_owned())
}

pub(super) fn aac_settings() -> arc::R<ns::Dictionary<ns::String, ns::Id>> {
    let format = ns::Number::with_u32(cat::audio::Format::MPEG4_AAC.0);
    let rate = ns::Number::with_f64(f64::from(MIX_RATE_HZ));
    let channels = ns::Number::with_u32(1);
    let bit_rate = ns::Number::with_u32(MIX_BIT_RATE_BPS);
    ns::Dictionary::with_keys_values(
        &[
            av::audio::all_formats_keys::id(),
            av::audio::all_formats_keys::sample_rate(),
            av::audio::all_formats_keys::number_of_channels(),
            av::audio::settings::encoder_propery_keys::bit_rate(),
        ],
        &[
            format.as_id_ref(),
            rate.as_id_ref(),
            channels.as_id_ref(),
            bit_rate.as_id_ref(),
        ],
    )
}
