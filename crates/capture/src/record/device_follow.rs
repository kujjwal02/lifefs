//! Follows device changes inside an open segment: swaps the mic make-before-break and
//! rebuilds the tap, by the rules in `devices`.

use std::time::Instant;

use capture::{CallAudioSource, CaptureError, OpenedStem, Stem};
use capture_protocol::DeviceChangeCause;
use stem_writer::Segment;

use super::feeds::{Feeds, StemFeed};
use super::{DeviceChange, LiveDevices, SegmentError, SegmentObserver, check_permissions};
use crate::devices::{DeliveredRate, Delivery, DeviceWatch, RebuildDecision};

mod mic;

use mic::follow_mic;

/// Applies the device rules once: hands the mic to a ready new stream, opens one when the rule
/// asks, and rebuilds the tap on evidence.
pub(super) fn follow_devices(
    segment: &mut Segment,
    observer: &mut impl SegmentObserver,
    devices: &mut LiveDevices,
) -> Result<(), SegmentError> {
    #[cfg(debug_assertions)]
    crate::inject::apply_due_audio_events(&mut devices.source);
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
        Err(error) => return give_up_tap_reopen(observer, watch, cause, &error),
    };
    let open_ms = u64::try_from(opened.open_duration.as_millis()).unwrap_or(0);
    let change = continue_on_new_tap(segment, remote, opened, cause)?;
    feeds.remote_rate = DeliveredRate::new();
    feeds.mic_peak_in_remote_zeros = 0.0;
    watch.tap_rebuilt();
    tracing::info!(
        audio.change_cause = %cause,
        device.open_ms = open_ms,
        audio.sample_rate_hz = change.rate_hz,
        "tap.rebuilt"
    );
    observer
        .device_changed(segment.number(), &change)
        .map_err(SegmentError::Report)
}

/// Logs a failed reopen and leaves the tap closed until the next try.
fn give_up_tap_reopen(
    observer: &mut impl SegmentObserver,
    watch: &mut DeviceWatch,
    cause: DeviceChangeCause,
    error: &CaptureError,
) -> Result<(), SegmentError> {
    tracing::error!(
        exception.message = %error,
        audio.change_cause = %cause,
        "tap.reopen_failed"
    );
    watch.tap_open_failed(cause);
    check_permissions(observer)
}

/// Continues the remote stem from the new tap's reader. Returns the change to report.
fn continue_on_new_tap(
    segment: &mut Segment,
    remote: &mut StemFeed,
    opened: OpenedStem,
    cause: DeviceChangeCause,
) -> Result<DeviceChange, SegmentError> {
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
    remote.delivery = Delivery::of_new_tap();
    remote.device_name = Some(new_device.clone());
    Ok(DeviceChange {
        stem: Stem::Remote,
        old_device,
        new_device,
        rate_hz,
        cause,
        mic_route: None,
    })
}
