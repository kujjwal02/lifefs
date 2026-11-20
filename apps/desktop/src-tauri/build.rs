// A build script reports a failure by panicking; there is no caller to return an error to.
#![allow(clippy::expect_used)]

/// Every command the webviews may call. Listing them makes Tauri check each call against the
/// window's capability, so a window reaches only the commands its capability file grants.
const COMMANDS: &[&str] = &[
    "server_connection",
    "reconnect_server",
    "desktop_preferences",
    "set_appearance",
    "set_notify_note_ready",
    "set_open_at_login",
    "open_settings",
    "open_inspector",
    "open_main",
    "take_pending_main_view",
    "hide_tray",
    "quit",
    "open_note",
    "open_notes_folder",
    "choose_notes_folder",
    "write_debug_bundle",
    "request_tab_stop",
    "request_huddle_stop",
    "outbox_status",
    "requeue_rejected_uploads",
    "refresh_source_switches",
    "set_source_switch",
    "permission_rows",
    "request_permission",
    "speech_model",
    "install_speech_model",
];

fn main() {
    tauri_build::try_build(
        tauri_build::Attributes::new()
            .app_manifest(tauri_build::AppManifest::new().commands(COMMANDS)),
    )
    .expect("the Tauri build step failed");
}
