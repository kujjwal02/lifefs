//! Records one segment of a call folder through the stem writer: 16 kHz stems placed by host
//! time, and `audio.json`. `record_segment` is the loop both `record` and `audio` run; each
//! passes a `SegmentObserver` that reports in its own format and says when to stop. The loop
//! also follows device changes: it swaps the mic and rebuilds the tap by the rules in
//! `devices`, inside the same segment, and closes the segment when the Mac goes to sleep.
//! A mic that delivers only exact zeros for 10 s gets a permission check; with the lid closed
//! it counts as lost, since macOS mutes the built-in mic then.

use std::path::Path;
use std::time::{Duration, Instant};

use capture::{
    CallAudioSource, CaptureError, IdleSleepBlock, MicMoment, MicPick, PermissionService,
    PowerEvent, Stem,
};
use capture_protocol::{DeviceChangeCause, MicRoute};
use stem_writer::{Segment, SegmentReport};

use crate::MicChoice;
use crate::devices::{DeliveredRate, DeviceWatch, MicCandidate};

mod cli;
mod device_follow;
mod feeds;
mod observer;
mod silence;
mod stem_lines;

pub(crate) use cli::{RecordRequest, record};
use device_follow::follow_devices;
use feeds::{Feeds, RecordStem, StemFeed};
pub(crate) use observer::{
    DeviceChange, LoopControl, SegmentEnd, SegmentError, SegmentObserver, StemStart,
};
use silence::check_digital_silence;
use stem_lines::StemLine;

/// The pick as the app's environment rows report it, with the default output read now: a mic
/// is picked at a segment start or a device change, so this never runs per buffer.
fn mic_route(pick: &MicPick) -> MicRoute {
    MicRoute {
        reason: pick.reason,
        transport: pick.transport,
        default_input: pick.default_input_name.clone(),
        default_input_transport: pick.default_input_transport,
        default_output: capture::default_devices().default_output,
    }
}

/// Drain often enough that a 65,536-sample ring at 48 kHz (1.4 s) never fills. Also bounds how
/// long a stop waits before the segment closes.
const DRAIN_INTERVAL: Duration = Duration::from_millis(50);

/// What `pmset -g assertions` names while stems are open.
const SLEEP_BLOCK_REASON: &str = "lifefs is recording a call";

/// One segment to record.
pub(crate) struct SegmentRequest<'a> {
    pub folder: &'a Path,
    pub number: u32,
    pub call_id: &'a str,
    pub platform: lifefs_core::Platform,
    pub mic: MicChoice,
    /// `CallStart` for the call's first segment only.
    pub mic_moment: MicMoment,
    /// The built-in mic the call's last segment skipped because the lid was closed.
    pub lid_muted_uid: Option<String>,
}

/// The open segment, as an observer sees it between drains.
pub(crate) struct LiveSegment<'a> {
    segment: &'a mut Segment,
    mic: &'a RecordStem,
    remote: Option<&'a RecordStem>,
    started: Instant,
}

/// Checks both permissions and reports them.
fn check_permissions(observer: &mut impl SegmentObserver) -> Result<(), SegmentError> {
    for service in PermissionService::AUDIO {
        observer
            .permission_checked(service, capture::permission_state(service))
            .map_err(SegmentError::Report)?;
    }
    Ok(())
}

impl LiveSegment<'_> {
    pub fn number(&self) -> u32 {
        self.segment.number()
    }

    pub fn elapsed(&self) -> Duration {
        self.started.elapsed()
    }

    /// The stem's status line. Resets its recent peak.
    fn status_line(&mut self, stem: Stem) -> Option<StemLine> {
        let record_stem = match stem {
            Stem::Mic => Some(self.mic),
            Stem::Remote => self.remote,
        }?;
        self.segment
            .take_progress(stem)
            .map(|progress| record_stem.status_line(progress))
    }

    /// The stem file's level since the last call.
    pub fn level(&mut self, stem: Stem) -> capture_protocol::StemLevel {
        let Some(level) = self.segment.take_level(stem) else {
            return capture_protocol::StemLevel::NoFile;
        };
        level
            .measured()
            .map_or(capture_protocol::StemLevel::Unmeasured, |measured| {
                capture_protocol::StemLevel::Measured {
                    rms_dbfs: measured.rms_dbfs,
                    peak_dbfs: measured.peak_dbfs,
                }
            })
    }

    /// The stem's counters. Resets its recent peak.
    pub fn counters(&mut self, stem: Stem) -> Option<capture_protocol::StreamCounters> {
        self.segment
            .take_progress(stem)
            .map(|progress| capture_protocol::StreamCounters {
                samples_in: progress.samples_in,
                samples_written: progress.samples_written,
            })
    }
}

/// A closed segment, with what the summary needs.
pub(crate) struct FinishedSegment {
    pub report: SegmentReport,
    pub end: SegmentEnd,
    pub stop_host_ns: u64,
    pub elapsed: Duration,
    /// The built-in mic skipped for a closed lid, for the call's next segment.
    pub lid_muted_uid: Option<String>,
    mic: RecordStem,
    remote: Option<RecordStem>,
}

/// The open devices and the rules that move them.
struct LiveDevices {
    source: CallAudioSource,
    feeds: Feeds,
    candidate: Option<MicCandidate>,
    watch: DeviceWatch,
    /// Why the mic counts as lost, when it was not its device that went: a closed lid.
    mic_lost_cause: Option<DeviceChangeCause>,
    /// The observer heard of the mic's current loss. A segment that starts with no mic has
    /// reported `mic_unavailable` instead, so it starts as reported.
    is_mic_loss_reported: bool,
}

/// Records one segment until the observer says stop: opens the mic, then the tap, drains both
/// every 50 ms, follows device changes, then closes the segment in teardown order. Idle sleep
/// stays off while the stems are open.
pub(crate) fn record_segment(
    request: &SegmentRequest<'_>,
    observer: &mut impl SegmentObserver,
) -> Result<FinishedSegment, SegmentError> {
    let mut segment = start_segment(request)?;
    let sleep_block = match hold_idle_sleep_off(observer) {
        Ok(block) => block,
        Err(error) => return Err(close_after_failed_open(segment, error, observer)),
    };
    if let Err(error) = check_permissions(observer) {
        return Err(close_after_failed_open(segment, error, observer));
    }
    // The opens below read the devices fresh, so changes from before this segment are spent.
    let _spent = capture::take_hal_changes();
    let (mut devices, mic_error) = match open_devices(&mut segment, request, observer) {
        Ok(opened) => opened,
        Err(error) => return Err(close_after_failed_open(segment, error, observer)),
    };

    let started = Instant::now();
    let recording = match mic_error {
        Some(error) => {
            tracing::warn!(exception.message = %error, "mic.unavailable_at_start");
            observer
                .mic_unavailable(request.number, None, None, &error.to_string())
                .map_err(SegmentError::Report)
        }
        None => Ok(()),
    }
    .and_then(|()| record_until_stopped(&mut segment, started, observer, &mut devices));

    // Teardown order: no callback runs after this, so the last drain holds every sample.
    devices.source.stop_callbacks();
    drop(devices.candidate.take());
    let stop_host_ns = capture::host_now_ns();
    let last_drain = devices.feeds.drain(&mut segment);
    let finished = segment.finish();
    drop(devices.source);
    drop(sleep_block);
    let report = finished.map_err(|error| SegmentError::Close(error.into()))?;
    let end = recording?;
    last_drain.map_err(SegmentError::Write)?;
    Ok(FinishedSegment {
        report,
        end,
        stop_host_ns,
        elapsed: started.elapsed(),
        lid_muted_uid: devices.watch.lid_muted_uid(),
        mic: devices.feeds.mic.stem,
        remote: devices.feeds.remote.map(|feed| feed.stem),
    })
}

fn start_segment(request: &SegmentRequest<'_>) -> Result<Segment, SegmentError> {
    let folder = request.folder;
    Segment::start(
        folder,
        request.number,
        request.call_id,
        request.platform,
        Box::new(capture::utc_anchor),
    )
    .map_err(|error| {
        SegmentError::Start(anyhow::Error::new(error).context(format!(
            "start segment {} in {}",
            request.number,
            folder.display()
        )))
    })
}

/// Holds idle sleep off while the stems are open. `None` when macOS refused: the observer
/// hears of it and the segment records anyway.
fn hold_idle_sleep_off(
    observer: &mut impl SegmentObserver,
) -> Result<Option<IdleSleepBlock>, SegmentError> {
    match IdleSleepBlock::hold(SLEEP_BLOCK_REASON) {
        Ok(block) => Ok(Some(block)),
        Err(error) => {
            tracing::warn!(exception.message = %error, "power.assertion_failed");
            observer
                .sleep_block_failed(&error)
                .map_err(SegmentError::Report)?;
            Ok(None)
        }
    }
}

/// Opens the mic, then the tap, while the segment drains the mic. The error beside the devices
/// says why the call has no safe mic, when it has none.
fn open_devices(
    segment: &mut Segment,
    request: &SegmentRequest<'_>,
    observer: &mut impl SegmentObserver,
) -> Result<(LiveDevices, Option<CaptureError>), SegmentError> {
    let mut watch = DeviceWatch::new(request.mic.rule(), request.lid_muted_uid.clone());
    let mic_request = watch.mic_request(request.mic_moment);
    let mut mic_stem = RecordStem::new(Stem::Mic);
    let mut drain_outcome = Ok(());
    let opened = CallAudioSource::open(mic_request, |mic_reader| {
        if drain_outcome.is_ok() {
            drain_outcome = mic_stem.drain(segment, mic_reader);
            segment.checkpoint_if_due();
        }
    });
    let (source, readers) = match (opened, drain_outcome) {
        (Ok(opened), Ok(())) => opened,
        (Err(error), _) => {
            // A refused permission is the likeliest cause a check can name. The open error is
            // the one to return, so a failed report here only goes to the log.
            if let Err(report_error) = check_permissions(observer) {
                tracing::error!(exception.message = %report_error, "permission.report_failed");
            }
            return Err(SegmentError::Open(error.into()));
        }
        (Ok(opened), Err(error)) => {
            drop(opened);
            return Err(SegmentError::Write(error));
        }
    };
    let (mic_reader, mic_error) = match readers.mic {
        Ok(opened) => (Some(opened.reader), None),
        Err(error) => (None, Some(error)),
    };
    let is_mic_loss_reported = source.mic().is_none();
    let devices = LiveDevices {
        source,
        feeds: Feeds {
            mic: StemFeed::new(mic_stem, mic_reader),
            remote: readers
                .remote
                .map(|opened| StemFeed::new(RecordStem::new(Stem::Remote), Some(opened.reader))),
            remote_rate: DeliveredRate::new(),
            mic_peak_in_remote_zeros: 0.0,
        },
        candidate: None,
        watch,
        mic_lost_cause: None,
        is_mic_loss_reported,
    };
    Ok((devices, mic_error))
}

/// Drains both stems every 50 ms and follows device changes until the observer says stop. The
/// caller finishes the segment whatever this returns.
fn record_until_stopped(
    segment: &mut Segment,
    started: Instant,
    observer: &mut impl SegmentObserver,
    devices: &mut LiveDevices,
) -> Result<SegmentEnd, SegmentError> {
    loop {
        devices.feeds.drain(segment).map_err(SegmentError::Write)?;
        if let Some(candidate) = devices.candidate.as_mut() {
            candidate.collect();
        }
        segment.checkpoint_if_due();
        let number = segment.number();
        devices
            .feeds
            .report(number, observer, devices.source.mic())?;
        observer
            .segment_events(number, segment.take_events())
            .map_err(SegmentError::Report)?;
        follow_devices(segment, observer, devices)?;
        check_digital_silence(devices, observer)?;
        let mut live = LiveSegment {
            segment: &mut *segment,
            mic: &devices.feeds.mic.stem,
            remote: devices.feeds.remote.as_ref().map(|feed| &feed.stem),
            started,
        };
        match observer
            .after_drain(&mut live)
            .map_err(SegmentError::Report)?
        {
            LoopControl::Continue => {}
            LoopControl::Stop => return Ok(SegmentEnd::Stopped),
            LoopControl::Sleep(ack) => return Ok(SegmentEnd::Sleep(ack)),
            LoopControl::Woke => return Ok(SegmentEnd::Woke),
        }
        std::thread::sleep(DRAIN_INTERVAL);
    }
}

/// Closes a segment whose devices did not all open, with whatever the mic wrote, so no empty
/// open segment is left behind. Returns the open error; a failed close is logged beside it.
fn close_after_failed_open(
    segment: Segment,
    open_error: SegmentError,
    observer: &mut impl SegmentObserver,
) -> SegmentError {
    match segment.finish() {
        Ok(report) => report_closed_segment(report, observer),
        Err(close_error) => {
            tracing::error!(exception.message = %close_error, "segment.close_failed");
        }
    }
    open_error
}

/// Sends the closed segment's events. A failed send is logged: the open error is the one
/// the caller returns.
fn report_closed_segment(report: SegmentReport, observer: &mut impl SegmentObserver) {
    if let Err(error) = observer.segment_events(report.number, report.events) {
        tracing::error!(exception.message = %error, "segment.report_failed");
    }
}

/// Starts the listeners a recording process needs: device changes, and sleep and wake sent to
/// `on_power`. Debug builds also start the injected timetable.
pub(crate) fn watch_devices_and_power(
    on_power: impl Fn(PowerEvent) + Clone + Send + Sync + 'static,
) -> Result<(), CaptureError> {
    #[cfg(debug_assertions)]
    crate::inject::start(on_power.clone());
    let devices = capture::watch_hal_changes();
    let power = capture::watch_system_power(on_power);
    if let (Err(_), Err(error)) = (&devices, &power) {
        tracing::warn!(exception.message = %error, "power.watch_failed");
    }
    devices.and(power)
}
