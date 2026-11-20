//! The remote stem: a Core Audio process tap on everything the system plays. Unsafe code: the IO
//! proc reads Core Audio's buffers through raw pointers, and this module makes the start, stop
//! and destroy calls itself. cidre's wrappers for those assert success when they
//! drop, which panics in debug builds once the aggregate has died under us.
#![allow(unsafe_code)]

use std::ptr::NonNull;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use cidre::{cat, cf, core_audio as ca, ns, os};

use crate::mac::os_error;
use crate::ring::{MonoPusher, stem_ring};
use crate::{CaptureError, StemFormat, StemReader};

mod aggregate;
mod io_proc;
mod watch;

pub(crate) use aggregate::AGGREGATE_DEVICE_NAME;
#[cfg(debug_assertions)]
pub use aggregate::probe_device_list_listener;
use aggregate::{AGGREGATE_UIDS, LIVE_AGGREGATES, create_aggregate, destroy_stale_aggregates};
use io_proc::io_proc;
use watch::{alive_address, whole_hz};

/// Keeps the tap running. Teardown runs in a fixed order: stop the device, destroy the IO proc,
/// let the caller drain, remove the listeners, destroy the aggregate, then the tap.
/// `stop_callbacks` does the first two; dropping does the rest. A failed start drops a partly
/// built source, which runs the same order.
pub struct RemoteSource {
    /// Taken out of cidre's `TapGuard`, whose drop asserts that destruction succeeds.
    tap: Option<ca::Obj>,
    aggregate: Option<ca::Device>,
    aggregate_uid: &'static str,
    proc_id: Option<ca::DeviceIoProcId>,
    is_running: bool,
    /// From `Box::leak`. Freed only after the IO proc is destroyed; leaked if that fails.
    callback: Option<NonNull<TapCallback>>,
    /// What the listeners saw. The IO proc reads the rate from it.
    watch: Arc<TapWatch>,
    is_listening: bool,
    is_watching_aggregate: bool,
}

/// What the tap's property listeners report. Each listener holds a reference it never gives
/// back: removing a listener does not wait for a call already running, so this must outlive
/// the source.
struct TapWatch {
    /// The tap's current rate. The format listener writes it and the IO proc reads it.
    sample_rate_hz: AtomicU32,
    /// Format changes that moved the rate, since the tap opened.
    format_changes: AtomicU32,
    is_aggregate_dead: AtomicBool,
}

/// The tap's state as its listeners last saw it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TapHealth {
    /// Format changes that moved the rate, since the tap opened.
    pub format_changes: u32,
    /// The HAL reported the aggregate device gone or no longer alive.
    pub is_aggregate_dead: bool,
}

// SAFETY: the callback pointer is owned by this source alone. The IO thread uses it only between
// start and IO proc destruction, both of which this source performs, from whatever thread holds
// it.
unsafe impl Send for RemoteSource {}

struct TapCallback {
    pusher: MonoPusher,
    watch: Arc<TapWatch>,
}

impl RemoteSource {
    /// Taps all system output, mixed to mono, in a private aggregate device whose only member is
    /// the tap. The output device stays out of the aggregate: adding it doubles the audio and
    /// blocks Zoom and Slack from joining calls.
    pub(crate) fn start() -> Result<(Self, StemReader), CaptureError> {
        destroy_stale_aggregates();

        // An empty exclude list: excluding this process broke Zoom on macOS 26.
        let tap_desc = ca::TapDesc::with_mono_global_tap_excluding_processes(&ns::Array::new());
        let tap = tap_desc
            .create_process_tap()
            .map_err(|error| os_error("AudioHardwareCreateProcessTap", error.0.get()))?;
        let tap_details = read_tap(&tap);
        let tap = into_tap_id(tap);
        let (asbd, tap_uid) = match tap_details {
            Ok(details) => details,
            Err(error) => {
                destroy_tap(tap);
                return Err(error);
            }
        };

        let format = StemFormat {
            sample_rate_hz: whole_hz(asbd.sample_rate),
            device_channels: u16::try_from(asbd.channels_per_frame).unwrap_or(1),
            device_name: AGGREGATE_DEVICE_NAME.to_owned(),
        };
        let watch = Arc::new(TapWatch {
            sample_rate_hz: AtomicU32::new(format.sample_rate_hz),
            format_changes: AtomicU32::new(0),
            is_aggregate_dead: AtomicBool::new(false),
        });
        let (pusher, reader) = stem_ring(format);
        let mut callback = NonNull::from(Box::leak(Box::new(TapCallback {
            pusher,
            watch: Arc::clone(&watch),
        })));
        let mut source = Self {
            tap: Some(tap),
            aggregate: None,
            aggregate_uid: AGGREGATE_UIDS[0],
            proc_id: None,
            is_running: false,
            callback: Some(callback),
            watch,
            is_listening: false,
            is_watching_aggregate: false,
        };

        source.listen_for_format_changes(tap);
        let (aggregate, aggregate_uid) = create_aggregate(&tap_uid)?;
        LIVE_AGGREGATES.fetch_add(1, Ordering::AcqRel);
        source.aggregate = Some(aggregate);
        source.aggregate_uid = aggregate_uid;
        source.watch_aggregate(aggregate);

        // SAFETY: the pointer came from a live Box, and no other reference to it exists until
        // the IO proc runs, which starts below.
        let callback = Some(unsafe { callback.as_mut() });
        let proc_id = aggregate
            .create_io_proc_id(io_proc, callback)
            .map_err(|error| os_error("AudioDeviceCreateIOProcID", error.0.get()))?;
        source.proc_id = Some(proc_id);
        // SAFETY: the proc belongs to this aggregate, and `source` keeps the callback it reads
        // alive until the proc is destroyed.
        let status = unsafe { AudioDeviceStart(aggregate, Some(proc_id)) };
        if !status.is_ok() {
            return Err(os_error("AudioDeviceStart", status.0));
        }
        source.is_running = true;
        Ok((source, reader))
    }

    /// The tap's current rate. It follows the output device, so it can change mid-call.
    #[must_use]
    pub fn current_sample_rate_hz(&self) -> u32 {
        self.watch.sample_rate_hz.load(Ordering::Relaxed)
    }

    /// What the listeners saw since the tap opened. Reads only this process's memory.
    #[must_use]
    pub fn health(&self) -> TapHealth {
        TapHealth {
            format_changes: self.watch.format_changes.load(Ordering::Relaxed),
            is_aggregate_dead: self.watch.is_aggregate_dead.load(Ordering::Relaxed),
        }
    }

    /// Reads whether the aggregate is still alive, after a device-list change: the alive
    /// listener alone can miss a removal. A failed read proves nothing; the next change reads
    /// again, and a dead tap that delivers nothing rebuilds as stalled anyway.
    pub fn check_alive(&self) {
        let Some(aggregate) = self.aggregate.as_ref() else {
            return;
        };
        let is_alive = match aggregate.prop::<u32>(&alive_address()) {
            Ok(alive) => alive != 0,
            Err(error) => {
                log_alive_read_failed(error.0.get());
                return;
            }
        };
        if !is_alive && !self.watch.is_aggregate_dead.swap(true, Ordering::Relaxed) {
            log_aggregate_found_dead();
        }
    }

    /// Counts a format change, as the format listener would. For debug builds' injected events.
    #[cfg(debug_assertions)]
    pub fn mark_format_changed(&self) {
        self.watch.format_changes.fetch_add(1, Ordering::Relaxed);
    }

    /// Stops the device but keeps the IO proc, so callbacks go stale the way a broken route
    /// leaves them. For debug builds' injected events.
    #[cfg(debug_assertions)]
    pub fn stall_for_test(&mut self) {
        let (Some(aggregate), Some(proc_id)) = (self.aggregate, self.proc_id) else {
            return;
        };
        if std::mem::take(&mut self.is_running) {
            // SAFETY: the proc belongs to this aggregate; `stop_callbacks` destroys it later.
            let status = unsafe { AudioDeviceStop(aggregate, Some(proc_id)) };
            tracing::info!(coreaudio.os_status = status.0, "tap.stalled_for_test");
        }
    }

    /// Destroys the aggregate under the running IO proc, the way a coreaudiod reset loses it.
    /// The source keeps the dead ID, so teardown meets the same failures as after a real loss.
    /// For debug builds' injected events.
    #[cfg(debug_assertions)]
    pub fn destroy_aggregate_for_test(&mut self) {
        if let Some(aggregate) = self.aggregate {
            // SAFETY: the call takes a plain object ID. Teardown tolerates the dead ID.
            let status = unsafe { AudioHardwareDestroyAggregateDevice(aggregate) };
            tracing::info!(
                coreaudio.os_status = status.0,
                "tap.aggregate_destroyed_for_test"
            );
        }
    }

    /// The UID the aggregate device was created with: the fixed one, or its fallback.
    #[must_use]
    pub fn aggregate_uid(&self) -> &'static str {
        self.aggregate_uid
    }

    /// Stops the device and destroys the IO proc. No callback runs after this returns, so the
    /// reader then holds every sample the tap delivered. The aggregate and the tap stay until
    /// drop.
    pub fn stop_callbacks(&mut self) {
        match (self.aggregate, self.proc_id.take()) {
            (Some(aggregate), Some(proc_id)) => {
                if std::mem::take(&mut self.is_running) {
                    stop_device(aggregate, proc_id);
                }
                if destroy_io_proc(aggregate, proc_id) {
                    self.free_callback();
                } else {
                    // A small leak beats a callback that writes into freed memory.
                    self.callback = None;
                }
            }
            // No proc was registered, so nothing else holds the callback.
            (Some(_) | None, None) => self.free_callback(),
            (None, Some(_)) => {
                log_proc_without_aggregate();
                self.callback = None;
            }
        }
    }

    fn free_callback(&mut self) {
        if let Some(callback) = self.callback.take() {
            // SAFETY: the pointer came from `Box::leak` in `start`, and no IO proc can reach it.
            drop(unsafe { Box::from_raw(callback.as_ptr()) });
        }
    }
}

fn stop_device(aggregate: ca::Device, proc_id: ca::DeviceIoProcId) {
    // SAFETY: the proc belongs to this aggregate. Called off the IO thread,
    // AudioDeviceStop returns only after the running IO cycle ends.
    let status = unsafe { AudioDeviceStop(aggregate, Some(proc_id)) };
    if !status.is_ok() {
        tracing::warn!(coreaudio.os_status = status.0, "tap.stop_failed");
    }
}

/// Whether Core Audio destroyed the proc, so it never calls it again.
fn destroy_io_proc(aggregate: ca::Device, proc_id: ca::DeviceIoProcId) -> bool {
    // SAFETY: the proc belongs to this aggregate. Once this call succeeds Core Audio
    // never calls the proc again, so freeing the callback afterwards is safe.
    let status = unsafe { AudioDeviceDestroyIOProcID(aggregate, proc_id) };
    if !status.is_ok() {
        tracing::warn!(coreaudio.os_status = status.0, "tap.destroy_proc_failed");
    }
    status.is_ok()
}

fn log_alive_read_failed(os_status: i32) {
    tracing::warn!(coreaudio.os_status = os_status, "tap.alive_read_failed");
}

fn log_aggregate_found_dead() {
    tracing::warn!(device.is_alive = false, "tap.aggregate_found_dead");
}

fn log_proc_without_aggregate() {
    tracing::warn!("tap.proc_without_aggregate");
}

impl Drop for RemoteSource {
    fn drop(&mut self) {
        self.stop_callbacks();
        self.stop_listening();
        self.stop_watching_aggregate();
        // The aggregate goes before the tap it contains.
        if let Some(aggregate) = self.aggregate.take() {
            // SAFETY: this source created the aggregate, and its proc is gone.
            let status = unsafe { AudioHardwareDestroyAggregateDevice(aggregate) };
            if !status.is_ok() {
                tracing::warn!(
                    coreaudio.os_status = status.0,
                    "tap.destroy_aggregate_failed"
                );
            }
            LIVE_AGGREGATES.fetch_sub(1, Ordering::AcqRel);
        }
        if let Some(tap) = self.tap.take() {
            destroy_tap(tap);
        }
    }
}

fn read_tap(
    tap: &ca::TapGuard,
) -> Result<(cat::AudioStreamBasicDesc, cidre::arc::R<cf::String>), CaptureError> {
    let asbd = tap
        .asbd()
        .map_err(|error| os_error("kAudioTapPropertyFormat", error.0.get()))?;
    check_format(&asbd)?;
    let tap_uid = tap
        .uid()
        .map_err(|error| os_error("kAudioTapPropertyUID", error.0.get()))?;
    Ok((asbd, tap_uid))
}

/// Takes the tap's ID out of cidre's guard, so a failed destroy is logged rather than asserted.
fn into_tap_id(tap: ca::TapGuard) -> ca::Obj {
    let tap_id: ca::Obj = **tap;
    // The guard holds only the ID, so forgetting it leaks nothing.
    std::mem::forget(tap);
    tap_id
}

fn destroy_tap(tap: ca::Obj) {
    // SAFETY: the call takes a plain object ID, and nothing of ours reads the tap after this.
    let status = unsafe { AudioHardwareDestroyProcessTap(tap) };
    if !status.is_ok() {
        tracing::warn!(coreaudio.os_status = status.0, "tap.destroy_tap_failed");
    }
}

fn check_format(asbd: &cat::AudioStreamBasicDesc) -> Result<(), CaptureError> {
    let is_float = asbd.format_flags.0 & cat::AudioFormatFlags::IS_FLOAT.0 != 0;
    if asbd.format == cat::AudioFormat::LINEAR_PCM && is_float && asbd.bits_per_channel == 32 {
        return Ok(());
    }
    Err(CaptureError::UnsupportedTapFormat {
        bits_per_channel: asbd.bits_per_channel,
        sample_kind: if is_float { "float" } else { "integer" },
    })
}

#[link(name = "CoreAudio", kind = "framework")]
unsafe extern "C-unwind" {
    fn AudioDeviceStart(device: ca::Device, proc_id: Option<ca::DeviceIoProcId>) -> os::Status;
    fn AudioDeviceStop(device: ca::Device, proc_id: Option<ca::DeviceIoProcId>) -> os::Status;
    fn AudioDeviceDestroyIOProcID(device: ca::Device, proc_id: ca::DeviceIoProcId) -> os::Status;
    fn AudioHardwareDestroyAggregateDevice(device: ca::Device) -> os::Status;
    fn AudioHardwareDestroyProcessTap(tap: ca::Obj) -> os::Status;
}
