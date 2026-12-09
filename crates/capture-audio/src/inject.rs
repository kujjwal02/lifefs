//! The capture helper's fault injection: the one way a debug build's live checks reach into the
//! audio crate's listeners. Release builds hold none of it, and the crate's other interface
//! carries no test seam.

use crate::mac::hal::{HalChanges, inject_hal_changes};
use crate::mac::sleep::{SleepAck, inject_powered_on};
use crate::mac::tap::probe_device_list_listener;

/// A system event the audio crate acts on as if the system had sent it.
#[derive(Debug, Clone, Copy)]
pub enum Injection {
    /// The default devices or the device list changed.
    HalChanged(HalChanges),
    /// The Mac woke, with the graphics on or off. A dark wake then waits for the real
    /// capabilities, which are on.
    PoweredOn { has_graphics: bool },
    /// Creates and destroys a private device, so the device-list listener fires twice.
    DeviceListProbe,
}

/// Runs the event through the same path a real one takes.
pub fn inject(injection: Injection) {
    match injection {
        Injection::HalChanged(changes) => inject_hal_changes(changes),
        Injection::PoweredOn { has_graphics } => inject_powered_on(has_graphics),
        Injection::DeviceListProbe => probe_device_list_listener(),
    }
}

/// A sleep ack no sleep waits on, for an injected will-sleep event.
#[must_use]
pub fn detached_sleep_ack() -> SleepAck {
    SleepAck::detached()
}
