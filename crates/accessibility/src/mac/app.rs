//! A running app by its bundle id.

use std::path::Path;

use objc2_app_kit::NSRunningApplication;
use objc2_foundation::NSString;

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
    let version = app
        .bundleURL()
        .and_then(|url| url.path())
        .and_then(|path| bundle_version(Path::new(&path.to_string())))
        .unwrap_or_else(|| "unknown".to_owned());
    Some(RunningApp {
        pid: app.processIdentifier(),
        version,
    })
}

// Read from the file each time: NSBundle caches a bundle by path for the life of the process, so
// it would keep the old version after the app updates itself.
fn bundle_version(bundle: &Path) -> Option<String> {
    let plist = std::fs::read_to_string(bundle.join("Contents/Info.plist")).ok()?;
    let after_key = plist.split_once("<key>CFBundleShortVersionString</key>")?.1;
    let value = after_key.trim_start().strip_prefix("<string>")?;
    let (version, _) = value.split_once("</string>")?;
    Some(version.trim().to_owned())
}
