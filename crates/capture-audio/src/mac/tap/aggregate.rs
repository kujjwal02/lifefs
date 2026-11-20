//! The private aggregate device that holds the tap: its create call, its UIDs, and the sweep that
//! destroys stale ones.

use std::sync::atomic::{AtomicUsize, Ordering};

use cidre::core_audio::aggregate_device_keys as agg_keys;
use cidre::{cf, core_audio as ca};

use super::AudioHardwareDestroyAggregateDevice;
use crate::CaptureError;
use crate::mac::hal::hal_devices;
use crate::mac::os_error;

pub(crate) const AGGREGATE_DEVICE_NAME: &str = "lifefs tap";

/// UIDs are global: the HAL refuses a second aggregate with a UID in use, even when the holder is
/// a private aggregate in another process that this one cannot list. A fixed UID lets stale
/// cleanup find a leftover we can see by its UID. The fallback UID covers one we cannot see.
pub(super) const AGGREGATE_UIDS: [&str; 2] = [
    "com.ujjwalkumar.meetingcapture.tap",
    "com.ujjwalkumar.meetingcapture.tap.fallback",
];

/// Aggregates of ours this process holds. Stale cleanup waits until none are live, so it never
/// destroys a running source's device.
pub(super) static LIVE_AGGREGATES: AtomicUsize = AtomicUsize::new(0);

/// Destroys every aggregate this process can see under our UIDs or our name, unless one of ours
/// is live. It finds public leftovers from any process and private ones from this process whose
/// destroy failed. The HAL frees a private aggregate when its process exits, kill -9 included.
pub(super) fn destroy_stale_aggregates() {
    let live = LIVE_AGGREGATES.load(Ordering::Acquire);
    if live > 0 {
        log_stale_cleanup_skipped(live);
        return;
    }
    let mut stale = Vec::new();
    stale.extend(stale_ids_by_uid());
    stale.extend(stale_ids_from_device_list());
    stale.sort_unstable();
    stale.dedup();

    let destroyed = stale
        .iter()
        .filter(|&&device_id| destroy_stale_aggregate(device_id))
        .count();
    log_stale_aggregates(stale.len(), destroyed);
}

fn log_stale_cleanup_skipped(live: usize) {
    tracing::info!(tap.live_aggregates = live, "tap.stale_cleanup_skipped");
}

fn log_stale_aggregates(found: usize, destroyed: usize) {
    tracing::info!(
        tap.stale_found = found,
        tap.stale_destroyed = destroyed,
        "tap.stale_aggregates"
    );
}

fn stale_ids_by_uid() -> Vec<u32> {
    let mut found = Vec::new();
    for uid in AGGREGATE_UIDS {
        match ca::Device::with_uid(&cf::String::from_str(uid)) {
            Ok(device) if !device.is_unknown() => found.push(device.0.0),
            Ok(_) => {}
            Err(error) => log_uid_lookup_failed(error.0.get()),
        }
    }
    found
}

fn stale_ids_from_device_list() -> Vec<u32> {
    match hal_devices() {
        Ok(devices) => devices
            .into_iter()
            .filter(|device| {
                device
                    .uid
                    .as_deref()
                    .is_some_and(|uid| AGGREGATE_UIDS.contains(&uid))
                    || device.name.as_deref() == Some(AGGREGATE_DEVICE_NAME)
            })
            .map(|device| device.id)
            .collect(),
        Err(error) => {
            tracing::warn!(exception.message = %error, "tap.device_list_failed");
            Vec::new()
        }
    }
}

/// Whether the HAL destroyed the aggregate.
fn destroy_stale_aggregate(device_id: u32) -> bool {
    // SAFETY: the call takes a plain object ID and frees no memory of ours. No source of ours
    // is live, so the aggregate is not in use by this process.
    let status = unsafe { AudioHardwareDestroyAggregateDevice(ca::Device(ca::Obj(device_id))) };
    if !status.is_ok() {
        tracing::warn!(
            coreaudio.os_status = status.0,
            device.id = device_id,
            "tap.stale_aggregate_destroy_failed"
        );
    }
    status.is_ok()
}

fn log_uid_lookup_failed(os_status: i32) {
    tracing::warn!(coreaudio.os_status = os_status, "tap.uid_lookup_failed");
}

/// Creates an empty private aggregate and destroys it 300 ms later, so this process's
/// device-list listener fires twice. It touches no device the user has. For debug builds'
/// injected events.
#[cfg(debug_assertions)]
pub fn probe_device_list_listener() {
    const PROBE_UID: &str = "com.ujjwalkumar.meetingcapture.probe";
    let uid = cf::String::from_str(PROBE_UID);
    let name = cf::String::from_str("lifefs probe");
    let desc = cf::DictionaryOf::with_keys_values(
        &[agg_keys::is_private(), agg_keys::name(), agg_keys::uid()],
        &[
            cf::Boolean::value_true().as_type_ref(),
            name.as_ref(),
            uid.as_ref(),
        ],
    );
    let device = match ca::AggregateDevice::with_desc(&desc) {
        Ok(device) => into_device_id(device),
        Err(error) => {
            log_probe_create_failed(error.0.get());
            return;
        }
    };
    log_probe_created(device.0.0);
    std::thread::sleep(std::time::Duration::from_millis(300));
    // SAFETY: the call takes a plain object ID this function created and nothing else uses.
    let status = unsafe { AudioHardwareDestroyAggregateDevice(device) };
    log_probe_destroyed(status.0);
}

#[cfg(debug_assertions)]
fn log_probe_created(device_id: u32) {
    tracing::info!(device.id = device_id, "tap.probe_created");
}

#[cfg(debug_assertions)]
fn log_probe_destroyed(os_status: i32) {
    tracing::info!(coreaudio.os_status = os_status, "tap.probe_destroyed");
}

#[cfg(debug_assertions)]
fn log_probe_create_failed(os_status: i32) {
    tracing::warn!(coreaudio.os_status = os_status, "tap.probe_create_failed");
}

/// Creates the aggregate under the fixed UID, or under the fallback UID if the first create
/// fails.
pub(super) fn create_aggregate(
    tap_uid: &cf::String,
) -> Result<(ca::Device, &'static str), CaptureError> {
    let [fixed_uid, fallback_uid] = AGGREGATE_UIDS;
    match ca::AggregateDevice::with_desc(&aggregate_desc(tap_uid, fixed_uid)) {
        Ok(device) => Ok((into_device_id(device), fixed_uid)),
        Err(error) => {
            log_aggregate_create_failed(error.0.get(), fixed_uid);
            let device = ca::AggregateDevice::with_desc(&aggregate_desc(tap_uid, fallback_uid))
                .map_err(|error| os_error("AudioHardwareCreateAggregateDevice", error.0.get()))?;
            Ok((into_device_id(device), fallback_uid))
        }
    }
}

fn log_aggregate_create_failed(os_status: i32, device_uid: &str) {
    tracing::warn!(
        coreaudio.os_status = os_status,
        device.uid = device_uid,
        "tap.aggregate_create_failed"
    );
}

/// Takes the aggregate's ID out of cidre's owner, so `RemoteSource` decides when to destroy it.
fn into_device_id(aggregate: ca::AggregateDevice) -> ca::Device {
    let device = *aggregate;
    // The owner holds only the ID, so forgetting it leaks nothing.
    std::mem::forget(aggregate);
    device
}

fn aggregate_desc(
    tap_uid: &cf::String,
    device_uid: &str,
) -> cidre::arc::R<cf::DictionaryOf<cf::String, cf::Type>> {
    let sub_tap =
        cf::DictionaryOf::with_keys_values(&[ca::sub_device_keys::uid()], &[tap_uid.as_type_ref()]);
    let device_uid = cf::String::from_str(device_uid);
    let device_name = cf::String::from_str(AGGREGATE_DEVICE_NAME);
    let tap_list = cf::ArrayOf::from_slice(&[sub_tap.as_ref()]);
    cf::DictionaryOf::with_keys_values(
        &[
            agg_keys::is_private(),
            agg_keys::tap_auto_start(),
            agg_keys::name(),
            agg_keys::uid(),
            agg_keys::tap_list(),
        ],
        &[
            cf::Boolean::value_true().as_type_ref(),
            cf::Boolean::value_false(),
            device_name.as_ref(),
            device_uid.as_ref(),
            &tap_list,
        ],
    )
}
