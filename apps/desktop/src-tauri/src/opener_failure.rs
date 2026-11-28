//! The opener's failure by name, for a log line. Its messages can hold the link, so they never
//! reach the log.

pub const fn opener_failure(error: &tauri_plugin_opener::Error) -> &'static str {
    match error {
        tauri_plugin_opener::Error::Io(_) => "io",
        tauri_plugin_opener::Error::Tauri(_) => "tauri",
        tauri_plugin_opener::Error::ForbiddenUrl { .. } => "forbidden_url",
        tauri_plugin_opener::Error::UnsupportedPlatform => "unsupported_platform",
        tauri_plugin_opener::Error::Json(_)
        | tauri_plugin_opener::Error::UnknownProgramName(_)
        | tauri_plugin_opener::Error::ForbiddenPath { .. }
        | tauri_plugin_opener::Error::NoParent(_)
        | tauri_plugin_opener::Error::FailedToConvertPathToFileUrl => "other",
        // The opener reveals paths over D-Bus on Linux only, where the VM lints this crate.
        #[cfg(target_os = "linux")]
        tauri_plugin_opener::Error::Zbus(_) => "other",
        // The opener's error is non-exhaustive, so a newer opener can add a cause.
        _ => "unknown",
    }
}
