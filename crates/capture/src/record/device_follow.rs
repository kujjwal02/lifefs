//! Follows device changes inside an open segment: swaps the mic make-before-break and
//! rebuilds the tap, by the rules in `devices`.

use std::time::Instant;

use capture::{CallAudioSource, CaptureError, MicRequest, OpenedStem, Stem};
use capture_protocol::DeviceChangeCause;
use stem_writer::Segment;

use super::feeds::{Feeds, StemFeed};
use super::{
    DeviceChange, LiveDevices, SegmentError, SegmentObserver, check_permissions, mic_route,
};
use crate::devices::{
    CandidateState, DeliveredRate, DeviceWatch, MicCandidate, MicSwap, RebuildDecision, Takeover,
};

/// Applies the device rules once: hands the mic to a ready new stream, opens one when the rule
/// asks, and rebuilds the tap on evidence.
pub(super) fn follow_devices(
    segment: &mut Segment,
    observer: &mut impl SegmentObserver,
    devices: &mut LiveDevices,
) -> Result<(), SegmentError> {
    let now = Instant::now();
    let changes = devices.watch.take_changes(now);
    if changes.default_output || changes.device_list {
        devices.feeds.remote_rate.log_next_window();
    }
    if changes.device_list
        && let Some(remote) = devices.source.remote()
    {
        remote.check_alive();
    }
    follow_mic(segment, observer, devices, now)?;
    follow_tap(segment, observer, devices, now)
}

/// Reports a lost mic once, hands the mic to a ready new stream, and opens one when the rule
/// asks.
fn follow_mic(
    segment: &mut Segment,
    observer: &mut impl SegmentObserver,
    devices: &mut LiveDevices,
    now: Instant,
) -> Result<(), SegmentError> {
    let LiveDevices {
        source,
        feeds,
        candidate,
        watch,
        mic_lost_cause,
        is_mic_loss_reported,
    } = devices;
    let lost_cause = source
        .mic()
        .is_none_or(capture::MicStream::is_lost)
        .then(|| mic_lost_cause.unwrap_or(DeviceChangeCause::MicLost));
    match lost_cause {
        Some(cause) if !*is_mic_loss_reported => {
            observer
                .stream_lost(segment.number(), Stem::Mic, cause)
                .map_err(SegmentError::Report)?;
            *is_mic_loss_reported = true;
        }
        Some(_) => {}
        None => *is_mic_loss_reported = false,
    }
    if let Some(waiting) = candidate.as_ref() {
        match waiting.state(now) {
            CandidateState::Waiting => {}
            CandidateState::Ready => {
                if let Some(ready) = candidate.take() {
                    take_over_mic(segment, observer, source, feeds, ready)?;
                    *mic_lost_cause = None;
                }
            }
            CandidateState::NoBuffers => {
                let cause = waiting.cause;
                tracing::error!(audio.change_cause = %cause, "mic.swap_no_buffers");
                drop(candidate.take());
                watch.mic_open_failed(now);
                // The old stream is gone too, so the stem has no mic until a later try.
                if cause != DeviceChangeCause::MicPickChanged {
                    let message = "the new mic stream delivered no buffer within 5 s";
                    drop_mic(segment, observer, source, feeds, cause, message)?;
                }
            }
        }
    } else if let Some(swap) = watch.mic_swap(now, source.mic(), lost_cause) {
        match swap {
            MicSwap::Open(cause, request) => {
                *candidate =
                    open_mic_candidate(segment, observer, source, feeds, watch, cause, request)?;
            }
            MicSwap::Unavailable(cause, error) => {
                drop_mic(segment, observer, source, feeds, cause, &error.to_string())?;
            }
        }
    }
    Ok(())
}

/// Rebuilds the tap when the evidence asks for it and the episode's limit allows it.
fn follow_tap(
    segment: &mut Segment,
    observer: &mut impl SegmentObserver,
    devices: &mut LiveDevices,
    now: Instant,
) -> Result<(), SegmentError> {
    let LiveDevices {
        source,
        feeds,
        watch,
        ..
    } = devices;
    let health = source.remote().map(capture::RemoteSource::health);
    // A rebuilt tap's quiet time counts from its open, not from the old tap's last buffer.
    let last_delivery = feeds.remote.as_ref().map(|feed| {
        feed.stem
            .last_delivery
            .map_or(feed.reader_opened_at, |at| at.max(feed.reader_opened_at))
    });
    let is_rate_mismatched = feeds.remote_rate.is_mismatched();
    if let Some(cause) = watch.tap_rebuild_cause(now, health, last_delivery, is_rate_mismatched) {
        match watch.take_rebuild(now) {
            RebuildDecision::Allowed => {
                rebuild_tap(segment, observer, source, feeds, watch, cause)?;
            }
            RebuildDecision::CoolingDown => {}
            RebuildDecision::Exhausted => {
                return Err(SegmentError::RebuildLimit {
                    rebuilds: watch.rebuild_count(),
                    cause,
                });
            }
        }
    }
    Ok(())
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
    tracing::info!(audio.change_cause = %cause, "mic.swap_opening");
    let mut drained = Ok(());
    let opened = CallAudioSource::open_mic(request, || {
        if drained.is_ok() {
            drained = feeds.drain(segment);
            segment.checkpoint_if_due();
        }
    });
    drained.map_err(SegmentError::Write)?;
    match opened {
        Ok((stream, opened)) => {
            tracing::info!(
                audio.change_cause = %cause,
                device.open_ms = u64::try_from(opened.open_duration.as_millis()).unwrap_or(0),
                "mic.swap_opened"
            );
            Ok(Some(MicCandidate::new(stream, opened.reader, cause)))
        }
        Err(error) => {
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
            Ok(None)
        }
    }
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

/// Closes the tap and writes its last buffers.
fn close_tap(
    segment: &mut Segment,
    source: &mut CallAudioSource,
    remote: &mut StemFeed,
) -> Result<(), SegmentError> {
    source.close_remote();
    remote.drain(segment).map_err(SegmentError::Write)?;
    if remote.reader.take().is_some() {
        remote.stem.start_reader(0);
    }
    Ok(())
}

/// Opens a new tap while the mic keeps draining. The outer error is a failed mic write, the
/// inner one a failed open.
fn reopen_tap(
    segment: &mut Segment,
    source: &mut CallAudioSource,
    mic: &mut StemFeed,
) -> Result<Result<OpenedStem, CaptureError>, SegmentError> {
    let mut drained = Ok(());
    let reopened = source.reopen_remote(|| {
        if drained.is_ok() {
            drained = mic.drain(segment);
            segment.checkpoint_if_due();
        }
    });
    drained.map_err(SegmentError::Write)?;
    Ok(reopened)
}

/// Closes the tap, writes its last buffers, and opens a new one. The mic keeps draining while
/// the new tap opens. A failed open leaves the tap closed until the next try.
fn rebuild_tap(
    segment: &mut Segment,
    observer: &mut impl SegmentObserver,
    source: &mut CallAudioSource,
    feeds: &mut Feeds,
    watch: &mut DeviceWatch,
    cause: DeviceChangeCause,
) -> Result<(), SegmentError> {
    let Some(remote) = feeds.remote.as_mut() else {
        return Ok(());
    };
    tracing::warn!(
        audio.change_cause = %cause,
        tap.rebuilds_in_episode = watch.rebuild_count(),
        "tap.rebuilding"
    );
    observer
        .stream_lost(segment.number(), Stem::Remote, cause)
        .map_err(SegmentError::Report)?;
    close_tap(segment, source, remote)?;
    let opened = match reopen_tap(segment, source, &mut feeds.mic)? {
        Ok(opened) => opened,
        Err(error) => {
            tracing::error!(
                exception.message = %error,
                audio.change_cause = %cause,
                "tap.reopen_failed"
            );
            watch.tap_open_failed(cause);
            return check_permissions(observer);
        }
    };
    let old_device = remote.device_name.clone();
    let new_device = opened.reader.format().device_name.clone();
    let rate_hz = opened.reader.format().sample_rate_hz;
    if segment.has_stem(Stem::Remote) {
        segment
            .switch_device(Stem::Remote, &new_device, rate_hz)
            .map_err(|error| SegmentError::Write(error.into()))?;
    }
    remote.reader = Some(opened.reader);
    remote.reader_opened_at = Instant::now();
    remote.device_name = Some(new_device.clone());
    feeds.remote_rate = DeliveredRate::new();
    feeds.mic_peak_in_remote_zeros = 0.0;
    watch.tap_rebuilt();
    tracing::info!(
        audio.change_cause = %cause,
        device.open_ms = u64::try_from(opened.open_duration.as_millis()).unwrap_or(0),
        audio.sample_rate_hz = rate_hz,
        "tap.rebuilt"
    );
    observer
        .device_changed(
            segment.number(),
            &DeviceChange {
                stem: Stem::Remote,
                old_device,
                new_device,
                rate_hz,
                cause,
                mic_route: None,
            },
        )
        .map_err(SegmentError::Report)
}
