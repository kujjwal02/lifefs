//! The Mac's power: its source, the internal battery's charge, Low Power Mode and the thermal
//! state. A value macOS does not report is `None`.
//! Behaviour from meeting-capture `crates/app/src/host_power.rs:52-210` at 9ea7e3a.

use objc2_core_foundation::{
    CFArray, CFBoolean, CFDictionary, CFNumber, CFRetained, CFString, CFType,
};
use objc2_foundation::{NSProcessInfo, NSProcessInfoThermalState};
use objc2_io_kit::{
    IOPSCopyPowerSourcesInfo, IOPSCopyPowerSourcesList, IOPSGetPowerSourceDescription,
    IOPSGetProvidingPowerSourceType,
};

/// What powers the Mac now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PowerSource {
    Ac,
    Battery,
}

/// Whether the internal battery charges. Absent on AC once it is full and holds its charge.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BatteryState {
    Charging,
    Discharging,
}

/// macOS's thermal pressure level.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThermalState {
    Nominal,
    Fair,
    Serious,
    Critical,
}

/// One read of the Mac's power.
#[derive(Debug, Clone, Copy, Default)]
pub struct PowerReading {
    pub source: Option<PowerSource>,
    /// Share of a full charge, 0 to 1.
    pub battery_charge: Option<f64>,
    pub battery_state: Option<BatteryState>,
    pub is_low_power_mode: Option<bool>,
    pub thermal_state: Option<ThermalState>,
}

/// Reads the power now. Every call is a quick `IOKit` or Foundation read.
#[must_use]
pub fn read_power() -> PowerReading {
    let process_info = NSProcessInfo::processInfo();
    let mut reading = PowerReading {
        is_low_power_mode: Some(process_info.isLowPowerModeEnabled()),
        thermal_state: match process_info.thermalState() {
            NSProcessInfoThermalState::Nominal => Some(ThermalState::Nominal),
            NSProcessInfoThermalState::Fair => Some(ThermalState::Fair),
            NSProcessInfoThermalState::Serious => Some(ThermalState::Serious),
            NSProcessInfoThermalState::Critical => Some(ThermalState::Critical),
            // A level a later macOS adds has no meaning here yet.
            _ => None,
        },
        ..PowerReading::default()
    };
    let Some(snapshot) = IOPSCopyPowerSourcesInfo() else {
        return reading;
    };
    // SAFETY: the snapshot comes from IOPSCopyPowerSourcesInfo, as the call requires.
    let providing = unsafe { IOPSGetProvidingPowerSourceType(Some(&snapshot)) };
    reading.source = providing.and_then(|source| match source.to_string().as_str() {
        "AC Power" => Some(PowerSource::Ac),
        "Battery Power" => Some(PowerSource::Battery),
        // "UPS Power" powers a desktop Mac only through its wall supply.
        _ => None,
    });
    read_battery(&snapshot, &mut reading);
    reading
}

/// Fills the internal battery's charge and state from the snapshot's sources.
fn read_battery(snapshot: &CFType, reading: &mut PowerReading) {
    // SAFETY: the snapshot comes from IOPSCopyPowerSourcesInfo, as the call requires.
    let Some(sources) = (unsafe { IOPSCopyPowerSourcesList(Some(snapshot)) }) else {
        return;
    };
    // SAFETY: IOPSCopyPowerSourcesList returns an array of CFTypeRef power source handles.
    let sources = unsafe { CFRetained::cast_unchecked::<CFArray<CFType>>(sources) };
    let type_key = CFString::from_static_str("Type");
    let current_key = CFString::from_static_str("Current Capacity");
    let max_key = CFString::from_static_str("Max Capacity");
    let charging_key = CFString::from_static_str("Is Charging");
    for source in sources.iter() {
        // SAFETY: the source handle comes from the same snapshot's list.
        let Some(description) =
            (unsafe { IOPSGetPowerSourceDescription(Some(snapshot), Some(&source)) })
        else {
            continue;
        };
        // SAFETY: a power source description is a dictionary keyed by CFString.
        let description =
            unsafe { CFRetained::cast_unchecked::<CFDictionary<CFString, CFType>>(description) };
        let is_internal_battery = description
            .get(&type_key)
            .and_then(|kind| kind.downcast::<CFString>().ok())
            .is_some_and(|kind| kind.to_string() == "InternalBattery");
        if !is_internal_battery {
            continue;
        }
        let capacity = |key: &CFString| {
            description
                .get(key)
                .and_then(|number| number.downcast::<CFNumber>().ok())
                .and_then(|number| number.as_f64())
        };
        if let (Some(current), Some(max)) = (capacity(&current_key), capacity(&max_key))
            && max > 0.0
        {
            reading.battery_charge = Some((current / max).clamp(0.0, 1.0));
        }
        let is_charging = description
            .get(&charging_key)
            .and_then(|flag| flag.downcast::<CFBoolean>().ok())
            .is_some_and(|flag| flag.as_bool());
        reading.battery_state = match (is_charging, reading.source) {
            (true, _) => Some(BatteryState::Charging),
            (false, Some(PowerSource::Battery)) => Some(BatteryState::Discharging),
            (false, Some(PowerSource::Ac) | None) => None,
        };
        break;
    }
}
