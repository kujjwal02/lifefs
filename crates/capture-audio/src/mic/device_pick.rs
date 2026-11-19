//! Picks the input device the mic rule allows and reads each device's transport.

use cpal::Device;
use cpal::traits::{DeviceTrait, HostTrait};

use super::{MicPick, MicRequest, MicRule, device_name, microphone_error};
use crate::{CaptureError, MicMoment, MicPickReason, MicTransport};

/// Whether `AvoidBluetooth` may record from a device with this transport when the built-in mic
/// is missing.
fn is_wired_alternative(transport: MicTransport) -> bool {
    match transport {
        MicTransport::BuiltIn | MicTransport::Other => true,
        MicTransport::Bluetooth
        | MicTransport::Aggregate
        | MicTransport::Virtual
        | MicTransport::Unknown => false,
    }
}
/// Virtual inputs that report a hardware-like transport, by name. Zoom's device is the one
/// several recorders had to block by name.
const VIRTUAL_INPUT_NAMES: [&str; 2] = ["ZoomAudioDevice", "Microsoft Teams Audio"];

pub(super) fn pick_device(request: &MicRequest) -> Result<(Device, MicPick), CaptureError> {
    let rule = request.rule;
    let host = cpal::default_host();
    let default = host
        .default_input_device()
        .ok_or(CaptureError::NoMicrophone)?;
    let default_transport = transport(&default);
    let is_default_skipped =
        request.skipped_uid.is_some() && device_uid(&default) == request.skipped_uid;
    let (device, reason) = match (rule, default_transport) {
        _ if is_default_skipped => {
            pick_alternative(&host, &default, request, AlternativeCause::Skipped)?
        }
        (MicRule::FollowDefault, _) => (default.clone(), MicPickReason::RuleFollowsDefault),
        (
            MicRule::AvoidBluetooth,
            MicTransport::BuiltIn | MicTransport::Aggregate | MicTransport::Other,
        ) => (default.clone(), MicPickReason::DefaultIsSafe),
        (MicRule::AvoidBluetooth, MicTransport::Bluetooth) => {
            pick_alternative(&host, &default, request, AlternativeCause::Bluetooth)?
        }
        (MicRule::AvoidBluetooth, MicTransport::Virtual) => {
            pick_alternative(&host, &default, request, AlternativeCause::Virtual)?
        }
        (MicRule::AvoidBluetooth, MicTransport::Unknown) => {
            pick_alternative(&host, &default, request, AlternativeCause::UnknownTransport)?
        }
    };
    let pick = MicPick {
        rule,
        reason,
        device_name: device_name(&device),
        device_uid: device_uid(&device),
        transport: transport(&device),
        default_input_name: device_name(&default),
        default_input_transport: default_transport,
    };
    Ok((device, pick))
}

/// Why the default input does not record.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AlternativeCause {
    Bluetooth,
    Virtual,
    UnknownTransport,
    Skipped,
}

impl AlternativeCause {
    /// The reason a pick names when the built-in mic records instead.
    fn reason(self) -> MicPickReason {
        match self {
            Self::Bluetooth => MicPickReason::DefaultIsBluetooth,
            Self::Virtual => MicPickReason::DefaultIsVirtual,
            Self::UnknownTransport => MicPickReason::DefaultTransportUnknown,
            Self::Skipped => MicPickReason::DefaultIsSkipped,
        }
    }
}

/// The built-in mic, else the first wired input. With neither, only a call start falls back
/// to a Bluetooth or unreadable default; a virtual or skipped default never records.
fn pick_alternative(
    host: &cpal::Host,
    default: &Device,
    request: &MicRequest,
    cause: AlternativeCause,
) -> Result<(Device, MicPickReason), CaptureError> {
    let inputs: Vec<(Device, MicTransport)> = host
        .input_devices()
        .map_err(|e| microphone_error("input_devices", &e))?
        .filter(|device| request.skipped_uid.is_none() || device_uid(device) != request.skipped_uid)
        .map(|device| {
            let transport = transport(&device);
            (device, transport)
        })
        .collect();
    let built_in = inputs
        .iter()
        .find(|(_, transport)| *transport == MicTransport::BuiltIn);
    let wired = inputs
        .iter()
        .find(|(_, transport)| is_wired_alternative(*transport));
    match (built_in, wired) {
        (Some((built_in, _)), _) => return Ok((built_in.clone(), cause.reason())),
        (None, Some((wired, _))) => return Ok((wired.clone(), MicPickReason::NoBuiltInMic)),
        (None, None) => {}
    }
    let default_name = device_name(default).unwrap_or_default();
    match (cause, request.moment) {
        (AlternativeCause::Virtual, MicMoment::CallStart | MicMoment::MidCall) => {
            Err(CaptureError::OnlyVirtualMicrophone { default_name })
        }
        (
            AlternativeCause::Bluetooth | AlternativeCause::UnknownTransport,
            MicMoment::CallStart,
        ) => {
            tracing::warn!(
                mic.reason = %cause.reason(),
                "mic.unsafe_fallback"
            );
            Ok((default.clone(), MicPickReason::NoAlternativeInput))
        }
        (AlternativeCause::Bluetooth | AlternativeCause::UnknownTransport, MicMoment::MidCall)
        | (AlternativeCause::Skipped, MicMoment::CallStart | MicMoment::MidCall) => {
            Err(CaptureError::NoSafeMicrophone {
                default_name,
                moment: request.moment,
            })
        }
    }
}

fn device_uid(device: &Device) -> Option<String> {
    device.id().ok().map(|id| id.id().to_owned())
}

/// On macOS cpal reports no Bluetooth interface type, so the transport comes from the HAL. cpal
/// 0.18.2's device ID there is the Core Audio device UID, which the HAL resolves to the same
/// device.
fn transport(device: &Device) -> MicTransport {
    let is_virtual_by_name = device_name(device)
        .is_some_and(|name| VIRTUAL_INPUT_NAMES.iter().any(|known| name.contains(known)));
    if is_virtual_by_name {
        return MicTransport::Virtual;
    }
    platform_transport(device)
}

#[cfg(target_os = "macos")]
fn platform_transport(device: &Device) -> MicTransport {
    use cidre::core_audio::DeviceTransportType;

    let Some(uid) = device_uid(device) else {
        return MicTransport::Unknown;
    };
    match crate::mac::hal::transport_type(&uid) {
        Some(transport) if crate::mac::hal::is_bluetooth_transport(transport) => {
            MicTransport::Bluetooth
        }
        Some(DeviceTransportType::BUILT_IN) => MicTransport::BuiltIn,
        // An aggregate that holds a Bluetooth mic opens it like the headset itself would. One
        // whose members cannot be read counts as unknown.
        Some(DeviceTransportType::AGGREGATE) => {
            match crate::mac::hal::aggregate_has_bluetooth(&uid) {
                Some(false) => MicTransport::Aggregate,
                Some(true) => MicTransport::Bluetooth,
                None => MicTransport::Unknown,
            }
        }
        Some(DeviceTransportType::VIRTUAL) => MicTransport::Virtual,
        Some(DeviceTransportType::UNKNOWN) | None => MicTransport::Unknown,
        // Core Audio's transport type is an open set of four-char codes.
        Some(_) => MicTransport::Other,
    }
}

#[cfg(not(target_os = "macos"))]
#[allow(
    clippy::match_same_arms,
    reason = "Unknown is named on its own so a reader sees it; the wildcard covers variants cpal adds later"
)]
fn platform_transport(device: &Device) -> MicTransport {
    use cpal::InterfaceType;

    match device.description().ok().map(|d| d.interface_type()) {
        Some(InterfaceType::BuiltIn) => MicTransport::BuiltIn,
        Some(InterfaceType::Bluetooth) => MicTransport::Bluetooth,
        Some(InterfaceType::Aggregate) => MicTransport::Aggregate,
        Some(InterfaceType::Virtual) => MicTransport::Virtual,
        Some(
            InterfaceType::Usb
            | InterfaceType::Pci
            | InterfaceType::FireWire
            | InterfaceType::Thunderbolt
            | InterfaceType::Hdmi
            | InterfaceType::Line
            | InterfaceType::Spdif
            | InterfaceType::Network
            | InterfaceType::DisplayPort,
        ) => MicTransport::Other,
        Some(InterfaceType::Unknown) | None => MicTransport::Unknown,
        // `InterfaceType` is non-exhaustive, so a variant added upstream needs this arm.
        Some(_) => MicTransport::Unknown,
    }
}
