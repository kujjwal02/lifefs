//! Host gauges every 10 s: CPU and memory of the app and of each capture helper, free space on
//! the call media's disk, and the Mac's power. Rows go to the day's metrics file, and into each
//! recording call's rows. Also writes the environment row at app start.
//!
//! `sysinfo` reads CPU, memory and disk. Power needs `IOKit` calls, which live in
//! `lifefs_desktop_macos::power`.
//! Behaviour from meeting-capture `crates/app/src/host_metrics.rs:20-218` and
//! `crates/app/src/host_power.rs:52-85` at 9ea7e3a.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use sysinfo::{
    DiskRefreshKind, Disks, Pid, Process, ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind,
};
use tauri::{AppHandle, Manager as _};
use telemetry::env::{EnvReason, EnvSnapshot, PowerState};
use telemetry::metrics::{GaugeAttributes, GaugeSample, GaugeSet, MetricsScope};

use crate::DesktopState;
use crate::sibling_binary::SiblingBinary;

const SAMPLE_INTERVAL: Duration = Duration::from_secs(10);
const SAMPLE_INTERVAL_MS: u32 = 10_000;
/// Samples sit on a 10 s grid that starts half an interval after the day's scope opens. The
/// scope writes its rows on a 10 s grid from its opening, so each sample lands mid-row and timer
/// jitter never puts two samples in one row or none in another.
const FIRST_SAMPLE_DELAY: Duration = Duration::from_secs(5);

/// A capture helper's job, from its first argument.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HelperCommand {
    Record,
    Video,
}

impl HelperCommand {
    const ALL: [Self; 2] = [Self::Record, Self::Video];

    fn as_str(self) -> &'static str {
        match self {
            Self::Record => "record",
            Self::Video => "video",
        }
    }

    /// The command of a child process that is a capture helper; `None` for any other child,
    /// such as the device watch, whose usage is too short to sample. The subcommand follows the
    /// helper's global folder flags.
    fn of(process: &Process) -> Option<Self> {
        let is_helper = process
            .exe()
            .and_then(Path::file_name)
            .is_some_and(|name| name == SiblingBinary::CaptureHelper.file_name());
        if !is_helper {
            return None;
        }
        process.cmd().iter().skip(1).find_map(|argument| {
            Self::ALL
                .into_iter()
                .find(|candidate| argument.as_os_str() == candidate.as_str())
        })
    }
}

/// Writes the app-start environment row, then samples the host every 10 s for the app's life.
pub fn start(app: &AppHandle) {
    let dirs = app.state::<DesktopState>().dirs().clone();
    let log_dir = dirs.logs();
    let start_log_dir = log_dir.clone();
    tauri::async_runtime::spawn_blocking(move || {
        if let Err(error) = env_snapshot().write(EnvReason::AppStart, &start_log_dir, None) {
            tracing::warn!(exception.message = %error, "could not write the environment row");
        }
    });
    let media_dir = dirs.call_media();
    let spawned = std::thread::Builder::new()
        .name("host-metrics".to_owned())
        .spawn(move || sample_forever(&log_dir, media_dir));
    if let Err(error) = spawned {
        tracing::warn!(exception.message = %error, "could not start the host metrics");
    }
}

fn sample_forever(log_dir: &Path, media_dir: PathBuf) {
    let opened_at = Instant::now();
    let scope = MetricsScope::open_daily(log_dir, SAMPLE_INTERVAL_MS);
    let mut gauges = GaugeSet::default();
    let mut probe = match HostProbe::new(media_dir) {
        Ok(probe) => probe,
        Err(error) => {
            tracing::warn!(
                exception.message = %error,
                "host metrics are unsupported on this system"
            );
            return;
        }
    };
    let mut next_sample_at = opened_at + FIRST_SAMPLE_DELAY;
    loop {
        std::thread::sleep(next_sample_at.saturating_duration_since(Instant::now()));
        let samples = probe.sample();
        gauges.set_all(&scope, &samples);
        lifefs_capture_supervisor::set_host_samples(&samples);
        next_sample_at += SAMPLE_INTERVAL;
        // A Mac that slept skips the samples it missed instead of taking them all at once.
        let now = Instant::now();
        while next_sample_at <= now {
            next_sample_at += SAMPLE_INTERVAL;
        }
    }
}

struct HostProbe {
    system: System,
    disks: Disks,
    media_dir: PathBuf,
    app_pid: Pid,
    cpu_count: f64,
    /// The processes the last sample found, which have a CPU time to measure the next from.
    sampled_pids: HashSet<Pid>,
}

impl HostProbe {
    fn new(media_dir: PathBuf) -> Result<Self, sysinfo::Error> {
        let cpu_count = std::thread::available_parallelism().map_or(1, std::num::NonZero::get);
        Ok(Self {
            system: System::new()?,
            disks: Disks::new()?,
            media_dir,
            app_pid: Pid::from_u32(std::process::id()),
            cpu_count: f64::from(u32::try_from(cpu_count).unwrap_or(u32::MAX)),
            sampled_pids: HashSet::new(),
        })
    }

    fn sample(&mut self) -> Vec<GaugeSample> {
        // Every process, so the helpers among the app's children are found, and one that exited
        // leaves sysinfo's list. The command line is read once per process.
        self.system.refresh_processes_specifics(
            ProcessesToUpdate::All,
            true,
            ProcessRefreshKind::nothing()
                .with_cpu()
                .with_memory()
                .with_exe(UpdateKind::OnlyIfNotSet)
                .with_cmd(UpdateKind::OnlyIfNotSet),
        );
        let mut followed: Vec<(Pid, GaugeAttributes)> =
            vec![(self.app_pid, vec![("service.name", "desktop")])];
        followed.extend(
            self.system
                .processes()
                .iter()
                .filter(|(_, process)| process.parent() == Some(self.app_pid))
                .filter_map(|(pid, process)| {
                    let command = HelperCommand::of(process)?;
                    Some((
                        *pid,
                        vec![
                            ("service.name", "capture"),
                            ("process.command", command.as_str()),
                        ],
                    ))
                }),
        );
        let mut samples = self.process_samples(followed);
        samples.extend(self.disk_sample());
        samples.extend(power_samples());
        samples
    }

    fn process_samples(&mut self, followed: Vec<(Pid, GaugeAttributes)>) -> Vec<GaugeSample> {
        let mut samples = Vec::new();
        let mut sampled_pids = HashSet::new();
        for (pid, attributes) in followed {
            let Some(process) = self.system.process(pid) else {
                continue;
            };
            sampled_pids.insert(pid);
            // A process's first refresh has no earlier CPU time to measure from, so its usage
            // reads as 0 or as its whole life's average.
            if self.sampled_pids.contains(&pid) {
                // sysinfo gives percent of one core; OpenTelemetry's utilization is a share of
                // all.
                samples.push(GaugeSample {
                    name: "process.cpu.utilization",
                    unit: "1",
                    attributes: attributes.clone(),
                    value: f64::from(process.cpu_usage()) / 100.0 / self.cpu_count,
                });
            }
            samples.push(GaugeSample {
                name: "process.memory.usage",
                unit: "By",
                attributes,
                value: bytes_value(process.memory()),
            });
        }
        self.sampled_pids = sampled_pids;
        samples
    }

    fn disk_sample(&mut self) -> Option<GaugeSample> {
        self.disks
            .refresh_specifics(true, DiskRefreshKind::nothing().with_storage());
        let media_disk = self
            .disks
            .iter()
            .filter(|disk| self.media_dir.starts_with(disk.mount_point()))
            .max_by_key(|disk| disk.mount_point().components().count())?;
        Some(GaugeSample {
            name: "system.filesystem.free",
            unit: "By",
            attributes: Vec::new(),
            value: bytes_value(media_disk.available_space()),
        })
    }
}

#[expect(
    clippy::cast_precision_loss,
    reason = "byte counts below 2^53, 8 PB, are exact"
)]
fn bytes_value(bytes: u64) -> f64 {
    bytes as f64
}

/// What the app says about the machine at its start: the OS version and the power source. Audio
/// routes come from the capture helper's reports, in the call's rows.
fn env_snapshot() -> EnvSnapshot {
    EnvSnapshot {
        os_version: System::os_version().ok(),
        power: Some(PowerState {
            source: power_source(),
        }),
        ..EnvSnapshot::default()
    }
}

#[cfg(target_os = "macos")]
fn power_source() -> Option<&'static str> {
    lifefs_desktop_macos::power::read_power()
        .source
        .map(power_source_code)
}

#[cfg(not(target_os = "macos"))]
fn power_source() -> Option<&'static str> {
    None
}

#[cfg(target_os = "macos")]
fn power_source_code(source: lifefs_desktop_macos::power::PowerSource) -> &'static str {
    use lifefs_desktop_macos::power::PowerSource;
    match source {
        PowerSource::Ac => "ac",
        PowerSource::Battery => "battery",
    }
}

/// The power gauges for one host sample. A value macOS does not report leaves its gauge out.
#[cfg(target_os = "macos")]
fn power_samples() -> Vec<GaugeSample> {
    use lifefs_desktop_macos::power::{BatteryState, ThermalState, read_power};

    let reading = read_power();
    let mut samples = Vec::new();
    if let Some(source) = reading.source {
        samples.push(GaugeSample {
            name: "host.power.source",
            unit: "1",
            attributes: vec![("host.power.source", power_source_code(source))],
            value: 1.0,
        });
    }
    if let Some(charge) = reading.battery_charge {
        // OpenTelemetry's `hw.battery.state` values.
        let attributes = reading
            .battery_state
            .map(|state| match state {
                BatteryState::Charging => "charging",
                BatteryState::Discharging => "discharging",
            })
            .map(|state| vec![("hw.battery.state", state)])
            .unwrap_or_default();
        samples.push(GaugeSample {
            name: "hw.battery.charge",
            unit: "1",
            attributes,
            value: charge,
        });
    }
    if let Some(is_low_power_mode) = reading.is_low_power_mode {
        samples.push(GaugeSample {
            name: "host.power.low_power_mode",
            unit: "1",
            attributes: Vec::new(),
            value: if is_low_power_mode { 1.0 } else { 0.0 },
        });
    }
    if let Some(thermal_state) = reading.thermal_state {
        // macOS's thermal pressure level as a number: 0 nominal to 3 critical.
        let level = match thermal_state {
            ThermalState::Nominal => 0.0,
            ThermalState::Fair => 1.0,
            ThermalState::Serious => 2.0,
            ThermalState::Critical => 3.0,
        };
        samples.push(GaugeSample {
            name: "host.thermal.state",
            unit: "1",
            attributes: Vec::new(),
            value: level,
        });
    }
    samples
}

#[cfg(not(target_os = "macos"))]
fn power_samples() -> Vec<GaugeSample> {
    Vec::new()
}
