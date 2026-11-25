//! A running app, by its bundle id or by the path of its binary.

use std::path::Path;

use objc2_app_kit::{NSRunningApplication, NSWorkspace};
use objc2_foundation::NSString;
use serde::Deserialize;

/// A running app: its pid and version.
pub struct RunningApp {
    pub pid: i32,
    pub version: String,
}

/// The first running app with `bundle_id`, such as `com.tinyspeck.slackmacgap`.
#[must_use]
pub fn running_app(bundle_id: &str) -> Option<RunningApp> {
    let bundle_id = NSString::from_str(bundle_id);
    let running = NSRunningApplication::runningApplicationsWithBundleIdentifier(&bundle_id);
    let app = running.iter().next()?;
    Some(running_app_of(&app))
}

/// The running app whose binary is `executable`. A bare binary, such as the dev desktop app
/// under `cargo tauri dev`, has no bundle id, so its path names it. Both paths are compared after
/// symlinks resolve.
#[must_use]
pub fn running_app_at(executable: &Path) -> Option<RunningApp> {
    let wanted = executable.canonicalize().ok()?;
    NSWorkspace::sharedWorkspace()
        .runningApplications()
        .iter()
        .find(|app| {
            app.executableURL()
                .and_then(|url| url.path())
                .and_then(|path| Path::new(&path.to_string()).canonicalize().ok())
                .is_some_and(|path| path == wanted)
        })
        .map(|app| running_app_of(&app))
}

fn running_app_of(app: &NSRunningApplication) -> RunningApp {
    let version = app
        .bundleURL()
        .and_then(|url| url.path())
        .and_then(|path| bundle_version(Path::new(&path.to_string())))
        .unwrap_or_else(|| "unknown".to_owned());
    RunningApp {
        pid: app.processIdentifier(),
        version,
    }
}

/// The app's `CFBundleShortVersionString`. Read from the file each time: `NSBundle` caches a
/// bundle by path for the life of the process, so it would keep the old version after the app
/// updates itself.
fn bundle_version(bundle: &Path) -> Option<String> {
    let info: InfoPlist = plist::from_file(bundle.join("Contents/Info.plist")).ok()?;
    Some(info.short_version)
}

#[derive(Deserialize)]
struct InfoPlist {
    #[serde(rename = "CFBundleShortVersionString")]
    short_version: String,
}
