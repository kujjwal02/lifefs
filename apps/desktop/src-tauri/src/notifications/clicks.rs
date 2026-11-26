//! Where a notification click goes: the menu, a Settings pane, a meeting or the inspector.

/// Routes each notification click to the window it names, for the life of the app.
pub fn route(app: &tauri::AppHandle) {
    let mut clicks = super::take_clicks(app);
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        loop {
            match super::next_click(&mut clicks).await {
                super::Click::Update | super::Click::Reminder | super::Click::Capture => {
                    crate::tray::open_menu(&app);
                }
                super::Click::PermissionSettings => {
                    crate::windows::open_settings(&app, crate::windows::SettingsPane::Recording);
                }
                // Setup lists every job that needs the owner, with its fix.
                super::Click::CallJobSettings => {
                    crate::windows::open_settings(&app, crate::windows::SettingsPane::Setup);
                }
                super::Click::Note { meeting_id } => open_meeting(&app, meeting_id),
                super::Click::Job { job_id } => {
                    crate::windows::open_inspector(&app, Some(job_id));
                }
            }
        }
    });
}

/// Opens the main window on the meeting a note notification names. A click target that is not a
/// meeting id opens Today instead.
fn open_meeting(app: &tauri::AppHandle, meeting_id: String) {
    let target = crate::main_view_ids::MeetingId::try_from(meeting_id).map_or_else(
        |_| {
            crate::log::warn(
                "notification.click_target_invalid",
                "a note notification named no meeting; opening Today",
            );
            crate::windows::MainTarget::Today
        },
        |meeting_id| crate::windows::MainTarget::Meeting {
            meeting_id,
            at_ms: 0,
        },
    );
    crate::windows::open_main(app, target);
}
