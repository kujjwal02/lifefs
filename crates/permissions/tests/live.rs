#![cfg(target_os = "macos")]
#![allow(clippy::unwrap_used)]
//! Do not run prompting checks from a terminal. See README for signed-app manual checks.
use lifefs_permissions::{Error, NativeBackend, PermissionBackend, login_item_status};
use lifefs_permissions::Permission;

#[tokio::test]
#[ignore = "Non-prompting status reads; intentionally excludes notification center outside an app"]
#[allow(
    clippy::print_stdout,
    reason = "a manual live check reports what it read"
)]
async fn live_status_reads_only() {
    // From a terminal these are the terminal app's answers: macOS attributes a tool to the app
    // that started it.
    for permission in [
        Permission::Microphone,
        Permission::SystemAudio,
        Permission::ScreenRecording,
        Permission::Accessibility,
        Permission::InputMonitoring,
        Permission::Calendar,
    ] {
        let state = NativeBackend.status(permission).await.unwrap();
        println!("{permission:?}: {state:?}");
    }
}

#[tokio::test]
#[ignore = "Verifies login status fails clearly outside the app without mutation"]
async fn live_unbundled_login_status() {
    assert!(matches!(
        login_item_status().await,
        Err(Error::AppBundleRequired)
    ));
}

// Prompting checks deliberately use the signed app's UI instead of cargo tests:
// a terminal test runner is the wrong responsible process for TCC attribution.
