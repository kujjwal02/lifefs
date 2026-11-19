//! The mic half of device following: reports a lost mic, opens a second stream beside the
//! recording one, and hands the stem to it make-before-break.

use std::time::Instant;

use capture::{CallAudioSource, CaptureError, MicRequest, MicStream, OpenedStem, Stem};
use capture_protocol::DeviceChangeCause;
use stem_writer::Segment;

use crate::devices::{CandidateState, DeviceWatch, MicCandidate, MicSwap, Takeover};
use crate::record::feeds::Feeds;
use crate::record::{
    DeviceChange, LiveDevices, SegmentError, SegmentObserver, check_permissions, mic_route,
};

/// Reports a lost mic once, hands the mic to a ready new stream, and opens one when the rule
/// asks.
pub(super) fn follow_mic(
    segment: &mut Segment,
    observer: &mut impl SegmentObserver,
    devices: &mut LiveDevices,
    now: Instant,
) -> Result<(), SegmentError> {
    let lost_cause = report_mic_loss(segment, observer, devices)?;
    if let Some(waiting) = devices.candidate.as_ref() {
        let state = waiting.state(now);
        let cause = waiting.cause;
        settle_candidate(segment, observer, devices, state, cause, now)
    } else {
        start_mic_swap(segment, observer, devices, now, lost_cause)
    }
}

/// The cause while the mic is lost or absent. Reports the loss once per loss.
fn report_mic_loss(
    segment: &Segment,
    observer: &mut impl SegmentObserver,
    devices: &mut LiveDevices,
) -> Result<Option<DeviceChangeCause>, SegmentError> {
    let lost_cause = devices
        .source
        .mic()
        .is_none_or(MicStream::is_lost)
        .then(|| devices.mic_lost_cause.unwrap_or(DeviceChangeCause::MicLost));
    match lost_cause {
        Some(cause) if !devices.is_mic_loss_reported => {
            observer
                .stream_lost(segment.number(), Stem::Mic, cause)
                .map_err(SegmentError::Report)?;
            devices.is_mic_loss_reported = true;
        }
        Some(_) => {}
        None => devices.is_mic_loss_reported = false,
    }
    Ok(lost_cause)
}

/// Acts on the waiting stream's state: hands the mic to a ready one, gives up a silent one.
fn settle_candidate(
    segment: &mut Segment,
    observer: &mut impl SegmentObserver,
    devices: &mut LiveDevices,
    state: CandidateState,
    cause: DeviceChangeCause,
    now: Instant,
) -> Result<(), SegmentError> {
    let LiveDevices {
        source,
        feeds,
        candidate,
        watch,
        mic_lost_cause,
        ..
    } = devices;
    match state {
        CandidateState::Waiting => Ok(()),
        CandidateState::Ready => {
            if let Some(ready) = candidate.take() {
                take_over_mic(segment, observer, source, feeds, ready)?;
                *mic_lost_cause = None;
            }
            Ok(())
        }
        CandidateState::NoBuffers => {
            tracing::error!(audio.change_cause = %cause, "mic.swap_no_buffers");
            drop(candidate.take());
            watch.mic_open_failed(now);
            // The old stream is gone too, so the stem has no mic until a later try.
            if cause != DeviceChangeCause::MicPickChanged {
                let message = "the new mic stream delivered no buffer within 5 s";
                drop_mic(segment, observer, source, feeds, cause, message)?;
            }
            Ok(())
        }
    }
}

/// Asks the rule what to do with the mic and does it: opens a second stream or drops the mic.
fn start_mic_swap(
    segment: &mut Segment,
    observer: &mut impl SegmentObserver,
    devices: &mut LiveDevices,
    now: Instant,
    lost_cause: Option<DeviceChangeCause>,
) -> Result<(), SegmentError> {
    let LiveDevices {
        source,
        feeds,
        candidate,
        watch,
        ..
    } = devices;
    match watch.mic_swap(now, source.mic(), lost_cause) {
        None => Ok(()),
        Some(MicSwap::Open(cause, request)) => {
            *candidate =
                open_mic_candidate(segment, observer, source, feeds, watch, cause, request)?;
            Ok(())
        }
        Some(MicSwap::Unavailable(cause, error)) => {
            drop_mic(segment, observer, source, feeds, cause, &error.to_string())
        }
    }
}

/// Opens a second mic stream beside the recording one. The loop keeps draining both stems
/// while it opens. A failed open is logged and tried again later. The old stream records on,
/// unless it is lost: then the stem has no mic until a later try opens one.
fn open_mic_candidate(
    segment: &mut Segment,
    observer: &mut impl SegmentObserver,
    source: &mut CallAudioSource,
    feeds: &mut Feeds,
    watch: &mut DeviceWatch,
    cause: DeviceChangeCause,
    request: MicRequest,
) -> Result<Option<MicCandidate>, SegmentError> {
    log_mic_swap_opening(cause);
    match open_mic_while_draining(segment, feeds, request)? {
        Ok((stream, opened)) => {
            log_mic_swap_opened(cause, &opened);
            Ok(Some(MicCandidate::new(stream, opened.reader, cause)))
        }
        Err(error) => {
            give_up_mic_open(segment, observer, source, feeds, watch, cause, &error)?;
            Ok(None)
        }
    }
}

fn log_mic_swap_opening(cause: DeviceChangeCause) {
    tracing::info!(audio.change_cause = %cause, "mic.swap_opening");
}

fn log_mic_swap_opened(cause: DeviceChangeCause, opened: &OpenedStem) {
    tracing::info!(
        audio.change_cause = %cause,
        device.open_ms = u64::try_from(opened.open_duration.as_millis()).unwrap_or(0),
        "mic.swap_opened"
    );
}

/// Opens a mic stream while both stems keep draining. The outer error is a failed write, the
/// inner one a failed open.
fn open_mic_while_draining(
    segment: &mut Segment,
    feeds: &mut Feeds,
    request: MicRequest,
) -> Result<Result<(MicStream, OpenedStem), CaptureError>, SegmentError> {
    let mut drained = Ok(());
    let opened = CallAudioSource::open_mic(request, || {
        if drained.is_ok() {
            drained = feeds.drain(segment);
            segment.checkpoint_if_due();
        }
    });
    drained.map_err(SegmentError::Write)?;
    Ok(opened)
}

/// Logs a failed open, schedules the retry, and drops a mic whose old stream is lost.
fn give_up_mic_open(
    segment: &mut Segment,
    observer: &mut impl SegmentObserver,
    source: &mut CallAudioSource,
    feeds: &mut Feeds,
    watch: &mut DeviceWatch,
    cause: DeviceChangeCause,
    error: &CaptureError,
) -> Result<(), SegmentError> {
    tracing::error!(
        exception.message = %error,
        audio.change_cause = %cause,
        "mic.swap_open_failed"
    );
    watch.mic_open_failed(Instant::now());
    check_permissions(observer)?;
    if cause != DeviceChangeCause::MicPickChanged {
        drop_mic(segment, observer, source, feeds, cause, &error.to_string())?;
    }
    Ok(())
}

/// Stops and releases the lost mic and leaves the stem with no reader, so it records a gap.
/// Reports once: a stem with no reader is already unavailable.
fn drop_mic(
    segment: &mut Segment,
    observer: &mut impl SegmentObserver,
    source: &mut CallAudioSource,
    feeds: &mut Feeds,
    cause: DeviceChangeCause,
    message: &str,
) -> Result<(), SegmentError> {
    if feeds.mic.reader.is_none() {
        return Ok(());
    }
    source.stop_mic();
    feeds.mic.drain(segment).map_err(SegmentError::Write)?;
    source.close_mic();
    feeds.mic.reader = None;
    feeds.mic.stem.start_reader(0);
    tracing::warn!(
        audio.change_cause = %cause,
        exception.message = message,
        "mic.unavailable"
    );
    observer
        .mic_unavailable(
            segment.number(),
            feeds.mic.device_name.as_deref(),
            Some(cause),
            message,
        )
        .map_err(SegmentError::Report)
}

/// Make-before-break: stops the old mic stream only now that the new one delivered, writes
/// the old stream's last buffers, then continues the stem from the new stream's first buffer
/// that holds sound and starts after the old one's end.
fn take_over_mic(
    segment: &mut Segment,
    observer: &mut impl SegmentObserver,
    source: &mut CallAudioSource,
    feeds: &mut Feeds,
    mut candidate: MicCandidate,
) -> Result<(), SegmentError> {
    let cause = candidate.cause;
    let old_device = feeds.mic.device_name.clone();
    source.stop_mic();
    feeds.mic.drain(segment).map_err(SegmentError::Write)?;
    // Buffers that arrived while the old stream stopped belong to the new one.
    candidate.collect();
    let has_sound = candidate.has_sound();
    let Takeover {
        stream,
        reader,
        stamps,
        samples,
        dropped_samples,
    } = candidate.take_over(feeds.mic.stem.last_end_ns);
    let route = mic_route(stream.pick());
    source.replace_mic(stream);
    let new_device = reader.format().device_name.clone();
    let rate_hz = stamps
        .first()
        .map_or(reader.format().sample_rate_hz, |stamp| stamp.sample_rate_hz);
    // A segment that started with no mic adds the stem here.
    let switched = if segment.has_stem(Stem::Mic) {
        segment.switch_device(Stem::Mic, &new_device, rate_hz)
    } else {
        segment.add_stem(Stem::Mic, &new_device, rate_hz)
    };
    switched.map_err(|error| SegmentError::Write(error.into()))?;
    let stem = &mut feeds.mic.stem;
    stem.start_reader(dropped_samples);
    stem.losses = reader.losses();
    stem.stamps = stamps;
    stem.samples = samples;
    stem.write_drained(segment, &new_device)
        .map_err(SegmentError::Write)?;
    feeds.mic.reader = Some(reader);
    feeds.mic.reader_opened_at = Instant::now();
    feeds.mic.device_name = Some(new_device.clone());
    tracing::info!(
        audio.change_cause = %cause,
        mic.has_sound = has_sound,
        mic.dropped_samples = dropped_samples,
        "mic.swapped"
    );
    observer
        .device_changed(
            segment.number(),
            &DeviceChange {
                stem: Stem::Mic,
                old_device,
                new_device,
                rate_hz,
                cause,
                mic_route: Some(route),
            },
        )
        .map_err(SegmentError::Report)
}
