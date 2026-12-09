//! Faults a debug build of the capture helper injects into the tap, so the tap's rebuild rules
//! run without touching the user's devices. Release builds do not contain this module.

use std::sync::atomic::Ordering;
use std::time::Duration;

use cidre::core_audio::aggregate_device_keys as agg_keys;
use cidre::{cf, core_audio as ca};

use super::{AudioDeviceStop, AudioHardwareDestroyAggregateDevice, RemoteSource};

/// The probe's aggregate lives this long, so the device-list listener sees it come and go.
const PROBE_LIFETIME: Duration = Duration::from_millis(300);
const PROBE_UID: &str = "com.ujjwalkumar.meetingcapture.probe";
const PROBE_NAME: &str = "lifefs probe";

impl RemoteSource {
    /// Counts a format change, as the format listener would.
    pub fn mark_format_changed(&self) {
        self.watch.format_changes.fetch_add(1, Ordering::Relaxed);
    }

    /// Stops the device but keeps the IO proc, so callbacks go stale the way a broken route
    /// leaves them.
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
}

/// Creates an empty private aggregate and destroys it 300 ms later, so this process's
/// device-list listener fires twice. It touches no device the user has.
pub(crate) fn probe_device_list_listener() {
    let Some(device) = create_probe_aggregate() else {
        return;
    };
    tracing::info!(device.id = device.0.0, "tap.probe_created");
    std::thread::sleep(PROBE_LIFETIME);
    // SAFETY: the call takes a plain object ID this function created and nothing else uses.
    let status = unsafe { AudioHardwareDestroyAggregateDevice(device) };
    tracing::info!(coreaudio.os_status = status.0, "tap.probe_destroyed");
}

/// The new empty private aggregate's ID, which the caller must destroy.
fn create_probe_aggregate() -> Option<ca::Device> {
    let uid = cf::String::from_str(PROBE_UID);
    let name = cf::String::from_str(PROBE_NAME);
    let desc = cf::DictionaryOf::with_keys_values(
        &[agg_keys::is_private(), agg_keys::name(), agg_keys::uid()],
        &[
            cf::Boolean::value_true().as_type_ref(),
            name.as_ref(),
            uid.as_ref(),
        ],
    );
    let aggregate = match ca::AggregateDevice::with_desc(&desc) {
        Ok(aggregate) => aggregate,
        Err(error) => {
            tracing::warn!(
                coreaudio.os_status = error.0.get(),
                "tap.probe_create_failed"
            );
            return None;
        }
    };
    let device = *aggregate;
    // cidre's owner asserts that its destroy succeeds; the caller destroys the ID itself.
    std::mem::forget(aggregate);
    Some(device)
}
