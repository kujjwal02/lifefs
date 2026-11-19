//! The permission check a run of digital zeros gets, and the closed-lid mic rule.

use std::time::{Duration, Instant};

use capture::{MicTransport, PermissionService, PermissionState, Stem};
use capture_protocol::DeviceChangeCause;

use super::feeds::Feeds;
use super::{LiveDevices, SegmentError, SegmentObserver};

/// A mic that delivered only digital zeros this long may have lost its permission: Core Audio
/// then delivers zeros with no error. A closed lid mutes the built-in mic the same way.
const MIC_ZERO_LIMIT: Duration = Duration::from_secs(10);
/// A tap that delivered only digital zeros this long while the mic heard a voice may have lost
/// its permission. A quiet call is silent too, hence the longer wait and the voice condition.
const REMOTE_ZERO_LIMIT: Duration = Duration::from_secs(60);
/// A mic peak at or above this counts as a voice for the tap's zero check.
const VOICE_PEAK: f32 = 0.05;

/// Core Audio hands a process without the permission digital zeros and no error, so each run
/// of zeros gets one permission check: 10 s on the mic, 60 s on the tap while the mic heard a
/// voice. A closed lid mutes the built-in mic to zeros too, so with the lid closed the mic
/// counts as lost and the next pick leaves it out.
pub(super) fn check_digital_silence(
    devices: &mut LiveDevices,
    observer: &mut impl SegmentObserver,
) -> Result<(), SegmentError> {
    let now = Instant::now();
    check_mic_silence(devices, observer, now)?;
    check_remote_silence(&mut devices.feeds, observer, now)
}

/// Checks the microphone permission once per run of mic zeros, then applies the lid rule.
fn check_mic_silence(
    devices: &mut LiveDevices,
    observer: &mut impl SegmentObserver,
    now: Instant,
) -> Result<(), SegmentError> {
    let mic = &mut devices.feeds.mic.stem;
    if mic.is_zero_run_checked || mic.zero_run(now).is_none_or(|run| run < MIC_ZERO_LIMIT) {
        return Ok(());
    }
    mic.is_zero_run_checked = true;
    tracing::warn!(capture.stem = %Stem::Mic, "stem.digital_silence");
    let service = PermissionService::Microphone;
    let state = capture::permission_state(service);
    observer
        .permission_checked(service, state)
        .map_err(SegmentError::Report)?;
    skip_lid_muted_mic(devices, state);
    Ok(())
}

/// Counts a permitted built-in mic as lost while the lid is closed, so the next pick leaves
/// it out.
fn skip_lid_muted_mic(devices: &mut LiveDevices, state: PermissionState) {
    if let Some(mic) = devices.source.mic()
        && state != PermissionState::Denied
        && mic.pick().transport == MicTransport::BuiltIn
        && crate::devices::is_lid_closed() == Some(true)
    {
        let pick = mic.pick();
        tracing::warn!("mic.lid_muted");
        devices.watch.skip_lid_muted_mic(pick.device_uid.clone());
        devices.mic_lost_cause = Some(DeviceChangeCause::MicLidClosed);
        mic.mark_lost();
    }
}

/// Checks the audio capture permission once per run of tap zeros in which the mic heard a
/// voice.
fn check_remote_silence(
    feeds: &mut Feeds,
    observer: &mut impl SegmentObserver,
    now: Instant,
) -> Result<(), SegmentError> {
    let Some(remote) = feeds.remote.as_mut() else {
        return Ok(());
    };
    // Sound on the tap ends its run of zeros, and with it the voice the mic heard in the run.
    feeds.mic_peak_in_remote_zeros = if remote.stem.drain_peak > 0.0 {
        0.0
    } else {
        feeds
            .mic_peak_in_remote_zeros
            .max(feeds.mic.stem.drain_peak)
    };
    if !remote.stem.is_zero_run_checked
        && feeds.mic_peak_in_remote_zeros >= VOICE_PEAK
        && remote
            .stem
            .zero_run(now)
            .is_some_and(|run| run >= REMOTE_ZERO_LIMIT)
    {
        remote.stem.is_zero_run_checked = true;
        tracing::warn!(capture.stem = %Stem::Remote, "stem.digital_silence");
        let service = PermissionService::AudioCapture;
        observer
            .permission_checked(service, capture::permission_state(service))
            .map_err(SegmentError::Report)?;
    }
    Ok(())
}
