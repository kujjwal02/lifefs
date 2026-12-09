//! The OpenTelemetry resource: which program, version, process and machine wrote the lines.

use std::time::{SystemTime, UNIX_EPOCH};

use serde::Serialize;
use sha2::{Digest as _, Sha256};

/// Each Rust program that logs. The name starts its log files and recorder dumps.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Service {
    /// The Tauri app with the tray.
    Desktop,
    /// `lifefs-server`.
    Server,
    /// The `lifefs` CLI.
    Cli,
    /// The desktop binary started by Chrome as the native messaging host.
    NativeHost,
    /// `lifefs-capture`, the audio helper the desktop app spawns.
    CaptureHelper,
    /// `lifefs-jobs`, the desktop job host the desktop app spawns.
    Jobs,
    /// `capture-check`, the fault injection check `just inject-check` runs.
    CaptureCheck,
}

/// A service name that names no service.
#[derive(Debug, thiserror::Error)]
#[error("field `{field}` is {text:?}; valid options: {options}")]
pub struct ServiceError {
    pub field: &'static str,
    pub text: String,
    pub options: String,
}

impl Service {
    pub const ALL: [Self; 7] = [
        Self::Desktop,
        Self::Server,
        Self::Cli,
        Self::NativeHost,
        Self::CaptureHelper,
        Self::Jobs,
        Self::CaptureCheck,
    ];

    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Desktop => "desktop",
            Self::Server => "server",
            Self::Cli => "cli",
            Self::NativeHost => "native-host",
            Self::CaptureHelper => "capture",
            Self::Jobs => "jobs",
            Self::CaptureCheck => "capture-check",
        }
    }

    /// Reads a service name from `field`, such as a CLI flag.
    ///
    /// # Errors
    ///
    /// [`ServiceError`] when `text` names no service. It lists the valid names.
    pub fn parse(field: &'static str, text: &str) -> Result<Self, ServiceError> {
        Self::ALL
            .into_iter()
            .find(|service| service.name() == text)
            .ok_or_else(|| ServiceError {
                field,
                text: text.to_owned(),
                options: Self::ALL.map(Self::name).join(", "),
            })
    }

    /// `recorder-<service>.jsonl`, the file a dump of this service's recorder goes to.
    #[must_use]
    pub fn recorder_file_name(self) -> String {
        format!("recorder-{}.jsonl", self.name())
    }
}

#[cfg(target_os = "macos")]
const OS_TYPE: &str = "darwin";
#[cfg(not(target_os = "macos"))]
const OS_TYPE: &str = std::env::consts::OS;

#[cfg(target_arch = "aarch64")]
const HOST_ARCH: &str = "arm64";
#[cfg(target_arch = "x86_64")]
const HOST_ARCH: &str = "amd64";
#[cfg(not(any(target_arch = "aarch64", target_arch = "x86_64")))]
const HOST_ARCH: &str = std::env::consts::ARCH;

/// Written once at the top of each log file a process opens, and in each recorder dump.
#[derive(Debug, Clone, Serialize)]
pub(crate) struct Resource {
    #[serde(rename = "service.name")]
    pub service_name: &'static str,
    #[serde(rename = "service.version")]
    pub service_version: &'static str,
    #[serde(rename = "service.instance.id")]
    pub instance_id: String,
    #[serde(rename = "process.pid")]
    pub pid: u32,
    #[serde(rename = "os.type")]
    pub os_type: &'static str,
    #[serde(rename = "host.arch")]
    pub host_arch: &'static str,
}

impl Resource {
    /// The resource of this process. The instance id is new on every start.
    pub(crate) fn of_this_process(service: Service, service_version: &'static str) -> Self {
        let pid = std::process::id();
        let started_ns = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |since| since.as_nanos());
        let mut hasher = Sha256::new();
        hasher.update(service.name().as_bytes());
        hasher.update(pid.to_le_bytes());
        hasher.update(started_ns.to_le_bytes());
        let digest = hasher.finalize();
        let instance_id = digest.iter().take(16).fold(String::new(), |mut hex, byte| {
            use std::fmt::Write as _;
            let _infallible = write!(hex, "{byte:02x}");
            hex
        });
        Self {
            service_name: service.name(),
            service_version,
            instance_id,
            pid,
            os_type: OS_TYPE,
            host_arch: HOST_ARCH,
        }
    }

    /// The seed for this process's span ids, from its instance id.
    pub(crate) fn span_id_seed(&self) -> u64 {
        self.instance_id
            .get(..16)
            .and_then(|hex| u64::from_str_radix(hex, 16).ok())
            .unwrap_or(1)
    }
}
