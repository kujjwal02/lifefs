//! Writes `call.mp4` with `AVAssetWriter`. The video passes through as `VideoToolbox` encoded it,
//! each frame moved to its place on the call timeline. The stem mix goes in as 16-bit PCM and
//! `AVFoundation` encodes it to AAC.
//!
//! The video track comes from `frames`, the audio track from `mix_track`.

use std::fs::File;
use std::path::Path;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use cidre::{arc, av, cm, ns};

use super::exception_reason;
use super::frames::VideoFrames;
use super::mix_track::{MixTrack, aac_settings};
use crate::plan::CallTimeline;
use crate::{FinalizeError, PARTIAL_FILE_NAME, remove_if_present};

/// Finishing writes the movie header after the last sample, under a second for an hour of call.
const FINISH_LIMIT: Duration = Duration::from_secs(600);
const INPUT_WAIT: Duration = Duration::from_millis(2);
/// The writer takes a frame or a mix block every few milliseconds. This long with neither means
/// it hangs.
const STALL_LIMIT: Duration = Duration::from_secs(60);

pub(crate) struct WrittenTracks {
    pub video_frame_count: u64,
    pub parts_shifted: u64,
    pub parts_reencoded: u64,
    /// The file's length: the timeline's, or longer when a shifted part ends past it.
    pub length_ns: u64,
}

/// Writes the timeline to a partial file beside `output`, then renames it into place.
pub(crate) fn write_call_mp4(
    folder: &Path,
    output: &Path,
    timeline: &CallTimeline,
) -> Result<WrittenTracks, FinalizeError> {
    let partial = folder.join(PARTIAL_FILE_NAME);
    let mp4_error = |message: String| FinalizeError::Mp4Write {
        path: output.to_owned(),
        message,
    };
    remove_if_present(&partial)?;
    let mut video = VideoFrames::new(folder, &timeline.parts);
    video.advance()?;
    let first_format = video
        .pending
        .as_ref()
        .and_then(|(sample, _)| sample.format_desc().map(cm::FormatDesc::retained));
    // A call with no video part gets the mix alone; placed parts must hold a frame.
    if first_format.is_none() && !timeline.parts.is_empty() {
        return Err(mp4_error("no video part holds a frame".to_owned()));
    }
    let mut mix = MixTrack::open(timeline, output)?;

    let mut writer = open_writer(&partial, first_format.as_deref()).map_err(mp4_error)?;
    writer.writer.start_session_at_src_time(cm::Time::zero());
    write_tracks(&mut writer, &mut video, &mut mix, output)?;
    // A shifted part may end past the timeline.
    let end_ns = timeline.length_ns.max(video.end_ns);
    close_writer(&mut writer.writer, folder, &partial, output, end_ns)?;
    Ok(WrittenTracks {
        video_frame_count: video.frame_count,
        parts_shifted: video.parts_shifted,
        parts_reencoded: video.parts_reencoded,
        length_ns: end_ns,
    })
}

/// Appends every frame and the whole mix, the earlier track first, until both are done.
fn write_tracks(
    writer: &mut OpenWriter,
    video: &mut VideoFrames<'_>,
    mix: &mut MixTrack,
    output: &Path,
) -> Result<(), FinalizeError> {
    let mp4_error = |message: String| FinalizeError::Mp4Write {
        path: output.to_owned(),
        message,
    };
    let mut is_video_done = false;
    let mut is_audio_done = false;
    let mut appended_at = Instant::now();
    while !(is_video_done && is_audio_done) {
        if !is_video_done && video.pending.is_none() {
            if let Some(input) = writer.video_input.as_mut() {
                input.mark_as_finished();
            }
            is_video_done = true;
        }
        if !is_audio_done && mix.is_done() {
            writer.audio_input.mark_as_finished();
            is_audio_done = true;
        }
        let video_next_ns = video.pending.as_ref().map(|(_, pts_ns)| *pts_ns);
        let audio_next_ns = (!is_audio_done).then(|| mix.next_ns());
        // The earlier track goes first; the writer holds one back while the other lags, so the
        // later one goes when the earlier is not ready.
        let is_video_first = match (video_next_ns, audio_next_ns) {
            (Some(video_ns), Some(audio_ns)) => video_ns <= audio_ns,
            (Some(_), None) => true,
            (None, _) => false,
        };
        let mut is_appended = false;
        for is_video in [is_video_first, !is_video_first] {
            if is_video
                && video_next_ns.is_some()
                && let Some(input) = writer.video_input.as_mut()
                && input.is_ready_for_more_media_data()
            {
                if let Some((sample, _)) = video.pending.take() {
                    append(input, &sample, &writer.writer).map_err(mp4_error)?;
                    video.frame_count += 1;
                }
                video.advance()?;
                is_appended = true;
                break;
            }
            if !is_video
                && audio_next_ns.is_some()
                && writer.audio_input.is_ready_for_more_media_data()
            {
                let sample = mix.next_block(output)?;
                append(&mut writer.audio_input, &sample, &writer.writer).map_err(mp4_error)?;
                is_appended = true;
                break;
            }
        }
        if is_appended {
            appended_at = Instant::now();
        } else if !is_video_done || !is_audio_done {
            wait_for_writer(&writer.writer, appended_at).map_err(mp4_error)?;
        }
    }
    Ok(())
}

/// Waits a moment for the writer to take more, and fails when it failed or hangs.
fn wait_for_writer(writer: &av::AssetWriter, appended_at: Instant) -> Result<(), String> {
    if writer.status() == av::AssetWriterStatus::Failed {
        return Err(writer_error(writer));
    }
    if appended_at.elapsed() >= STALL_LIMIT {
        return Err(format!(
            "the writer took nothing for {} s",
            STALL_LIMIT.as_secs()
        ));
    }
    std::thread::sleep(INPUT_WAIT);
    Ok(())
}

/// A writer that cancels itself when dropped mid-write, so an error leaves no writer holding
/// the partial file open.
struct CancelUnfinished(arc::R<av::AssetWriter>);

impl std::ops::Deref for CancelUnfinished {
    type Target = av::AssetWriter;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl std::ops::DerefMut for CancelUnfinished {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}

impl Drop for CancelUnfinished {
    fn drop(&mut self) {
        // AVFoundation raises on a cancel once the writer has finished or failed.
        if self.0.status() == av::AssetWriterStatus::Writing {
            self.0.cancel_writing();
        }
    }
}

/// Ends the session at `end_ns`, finishes the file and renames it into place.
fn close_writer(
    writer: &mut av::AssetWriter,
    folder: &Path,
    partial: &Path,
    output: &Path,
    end_ns: u64,
) -> Result<(), FinalizeError> {
    let mp4_error = |message: String| FinalizeError::Mp4Write {
        path: output.to_owned(),
        message,
    };
    writer
        .end_session_at_src_time(cm::Time::new(
            i64::try_from(end_ns).unwrap_or(i64::MAX),
            1_000_000_000,
        ))
        .map_err(|exception| mp4_error(exception_reason(exception)))?;
    finish(writer).map_err(mp4_error)?;
    // On disk before the rename, so a power cut never leaves a short `call.mp4` that the
    // manifest would list.
    File::open(partial)
        .and_then(|handle| handle.sync_all())
        .map_err(|source| FinalizeError::Io {
            path: partial.to_owned(),
            source,
        })?;
    std::fs::rename(partial, output).map_err(|source| FinalizeError::Io {
        path: output.to_owned(),
        source,
    })?;
    File::open(folder)
        .and_then(|handle| handle.sync_all())
        .map_err(|source| FinalizeError::Io {
            path: folder.to_owned(),
            source,
        })?;
    Ok(())
}

/// An MP4 writer at `partial` with an AAC audio input and, when the call has video, a
/// passthrough video input, started.
fn open_writer(
    partial: &Path,
    first_format: Option<&cm::FormatDesc>,
) -> Result<OpenWriter, String> {
    let url = ns::Url::with_fs_path_str(&partial.to_string_lossy(), false);
    let mut writer = av::AssetWriter::with_url_and_file_type(&url, av::FileType::mp4())
        .map_err(|error| error.localized_desc().to_string())?;
    let video_input = match first_format {
        Some(first_format) => {
            let mut input =
                av::AssetWriterInput::with_media_type_output_settings_source_format_hint(
                    av::MediaType::video(),
                    None,
                    Some(first_format),
                )
                .map_err(exception_reason)?;
            input.set_expects_media_data_in_real_time(false);
            Some(input)
        }
        None => None,
    };
    let mut audio_input = av::AssetWriterInput::with_media_type_and_output_settings(
        av::MediaType::audio(),
        Some(&aac_settings()),
    )
    .map_err(exception_reason)?;
    audio_input.set_expects_media_data_in_real_time(false);
    if let Some(input) = &video_input {
        writer.add_input(input).map_err(exception_reason)?;
    }
    writer.add_input(&audio_input).map_err(exception_reason)?;
    if !writer.start_writing() {
        return Err(writer_error(&writer));
    }
    Ok(OpenWriter {
        writer: CancelUnfinished(writer),
        video_input,
        audio_input,
    })
}

struct OpenWriter {
    writer: CancelUnfinished,
    video_input: Option<arc::R<av::AssetWriterInput>>,
    audio_input: arc::R<av::AssetWriterInput>,
}

fn append(
    input: &mut av::AssetWriterInput,
    sample: &cm::SampleBuf,
    writer: &av::AssetWriter,
) -> Result<(), String> {
    match input.append_sample_buf(sample) {
        Ok(true) => Ok(()),
        Ok(false) => Err(writer_error(writer)),
        Err(exception) => Err(exception_reason(exception)),
    }
}

fn finish(writer: &mut av::AssetWriter) -> Result<(), String> {
    let (done, finished) = mpsc::sync_channel(1);
    writer.finish_writing_with_ch(move || {
        let _unheard = done.try_send(());
    });
    finished.recv_timeout(FINISH_LIMIT).map_err(|_| {
        format!(
            "the writer did not finish within {} s",
            FINISH_LIMIT.as_secs()
        )
    })?;
    match writer.status() {
        av::AssetWriterStatus::Completed => Ok(()),
        av::AssetWriterStatus::Unknown
        | av::AssetWriterStatus::Writing
        | av::AssetWriterStatus::Failed
        | av::AssetWriterStatus::Cancelled => Err(writer_error(writer)),
    }
}

fn writer_error(writer: &av::AssetWriter) -> String {
    writer.error().map_or_else(
        || format!("status {:?}", writer.status()),
        |error| error.localized_desc().to_string(),
    )
}
