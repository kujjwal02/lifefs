//! The property listeners that report a tap format change and the death of the aggregate device.

use std::sync::Arc;
use std::sync::atomic::Ordering;

use cidre::{cat, core_audio as ca, os};

use super::{RemoteSource, TapWatch};

impl RemoteSource {
    pub(super) fn listen_for_format_changes(&mut self, tap: ca::Obj) {
        let watch = Arc::into_raw(Arc::clone(&self.watch)).cast_mut();
        match tap.add_prop_listener(&format_address(), tap_format_changed, watch) {
            Ok(()) => self.is_listening = true,
            Err(error) => {
                log_format_listener_failed(error.0.get());
                // SAFETY: the pointer came from `Arc::into_raw` above, and the listener that
                // would have used it was never registered.
                drop(unsafe { Arc::from_raw(watch) });
                return;
            }
        }
        self.reread_format(tap);
    }

    /// The format may have changed between the first read and the registration.
    fn reread_format(&self, tap: ca::Obj) {
        match tap.prop::<cat::AudioStreamBasicDesc>(&format_address()) {
            Ok(asbd) => self
                .watch
                .sample_rate_hz
                .store(whole_hz(asbd.sample_rate), Ordering::Relaxed),
            Err(error) => log_format_read_failed(error.0.get()),
        }
    }

    pub(super) fn stop_listening(&mut self) {
        let Some(tap) = self.tap else {
            return;
        };
        if !std::mem::take(&mut self.is_listening) {
            return;
        }
        let watch = Arc::as_ptr(&self.watch).cast_mut();
        if let Err(error) = tap.remove_prop_listener(&format_address(), tap_format_changed, watch) {
            log_format_listener_remove_failed(error.0.get());
        }
    }

    /// Hears the aggregate die: coreaudiod restarted, or the HAL dropped it.
    pub(super) fn watch_aggregate(&mut self, aggregate: ca::Device) {
        let watch = Arc::into_raw(Arc::clone(&self.watch)).cast_mut();
        match aggregate.add_prop_listener(&alive_address(), aggregate_alive_changed, watch) {
            Ok(()) => self.is_watching_aggregate = true,
            Err(error) => {
                log_alive_listener_failed(error.0.get());
                // SAFETY: the pointer came from `Arc::into_raw` above, and the listener that
                // would have used it was never registered.
                drop(unsafe { Arc::from_raw(watch) });
            }
        }
    }

    pub(super) fn stop_watching_aggregate(&mut self) {
        let Some(aggregate) = self.aggregate else {
            return;
        };
        if !std::mem::take(&mut self.is_watching_aggregate) {
            return;
        }
        let watch = Arc::as_ptr(&self.watch).cast_mut();
        if let Err(error) =
            aggregate.remove_prop_listener(&alive_address(), aggregate_alive_changed, watch)
        {
            log_alive_listener_remove_failed(error.0.get());
        }
    }
}

fn log_format_listener_failed(os_status: i32) {
    tracing::warn!(
        coreaudio.os_status = os_status,
        "tap.format_listener_failed"
    );
}

fn log_format_read_failed(os_status: i32) {
    tracing::warn!(coreaudio.os_status = os_status, "tap.format_read_failed");
}

fn log_format_listener_remove_failed(os_status: i32) {
    tracing::warn!(
        coreaudio.os_status = os_status,
        "tap.format_listener_remove_failed"
    );
}

fn log_alive_listener_failed(os_status: i32) {
    tracing::warn!(coreaudio.os_status = os_status, "tap.alive_listener_failed");
}

/// A dead aggregate refuses the remove too; the listener died with it.
fn log_alive_listener_remove_failed(os_status: i32) {
    tracing::info!(
        coreaudio.os_status = os_status,
        "tap.alive_listener_remove_failed"
    );
}

fn log_format_changed(sample_rate_hz: u32, previous_hz: u32) {
    tracing::info!(
        audio.sample_rate_hz = sample_rate_hz,
        audio.previous_sample_rate_hz = previous_hz,
        "tap.format_changed"
    );
}

fn format_address() -> ca::PropAddr {
    ca::PropSelector::TAP_FORMAT.global_addr()
}

pub(super) fn alive_address() -> ca::PropAddr {
    ca::PropSelector::DEVICE_IS_ALIVE.global_addr()
}

extern "C-unwind" fn tap_format_changed(
    tap: ca::Obj,
    _address_count: u32,
    _addresses: *const ca::PropAddr,
    watch: *mut TapWatch,
) -> os::Status {
    // SAFETY: the listener owns a reference to the watch that is never released, so the watch
    // outlives every call.
    let Some(watch) = (unsafe { watch.as_ref() }) else {
        return os::Status::NO_ERR;
    };
    match tap.prop::<cat::AudioStreamBasicDesc>(&format_address()) {
        Ok(asbd) => {
            let sample_rate_hz = whole_hz(asbd.sample_rate);
            let previous_hz = watch.sample_rate_hz.swap(sample_rate_hz, Ordering::Relaxed);
            if previous_hz != sample_rate_hz {
                watch.format_changes.fetch_add(1, Ordering::Relaxed);
            }
            log_format_changed(sample_rate_hz, previous_hz);
        }
        Err(error) => log_format_read_failed(error.0.get()),
    }
    os::Status::NO_ERR
}

extern "C-unwind" fn aggregate_alive_changed(
    aggregate: ca::Obj,
    _address_count: u32,
    _addresses: *const ca::PropAddr,
    watch: *mut TapWatch,
) -> os::Status {
    // SAFETY: the listener owns a reference to the watch that is never released.
    let Some(watch) = (unsafe { watch.as_ref() }) else {
        return os::Status::NO_ERR;
    };
    // An aggregate the HAL already removed refuses the read, which means the same.
    let is_alive = aggregate
        .prop::<u32>(&alive_address())
        .is_ok_and(|alive| alive != 0);
    if !is_alive {
        watch.is_aggregate_dead.store(true, Ordering::Relaxed);
    }
    tracing::info!(device.is_alive = is_alive, "tap.aggregate_alive_changed");
    os::Status::NO_ERR
}

#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "Core Audio rates are whole numbers well inside u32"
)]
pub(super) fn whole_hz(sample_rate: f64) -> u32 {
    sample_rate as u32
}
