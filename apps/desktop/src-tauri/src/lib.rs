//! The lifefs desktop app: a menu bar app with a native menu, a Settings window, notifications,
//! a signed updater, the login item, the native messaging manifest and the outbox drainer. The
//! menu stores nothing: every row is a server read or the source pauses on this Mac.

pub mod app_dirs;
mod ask_turns;
mod bindings;
mod bundle;
mod call_folder_file;
mod call_job_watch;
mod call_jobs;
mod call_permissions;
mod call_route;
mod call_stop;
mod capture;
#[cfg(target_os = "macos")]
mod click_press;
mod commands;
mod detectors;
mod device_pauses;
mod drive_copy;
mod edit_overwrite;
mod extension_call_status;
mod google_links;
mod host_log_lines;
mod host_metrics;
pub mod host_mode;
mod huddle;
mod job_host;
mod job_retry;
mod job_watch;
mod jobs;
mod live_calls;
mod local_models;
mod log;
mod logs_folder;
mod mac_calls;
mod main_view_ids;
// macOS alone hands the app a URL of a registered scheme (`RunEvent::Opened`).
mod io_failure;
#[cfg(target_os = "macos")]
mod media_links;
mod media_protocol;
mod media_purge;
mod meet_extension;
mod menu_actions;
mod native_manifest;
mod note_template;
mod notifications;
mod opener_failure;
pub mod outbox_drain;
mod pause_menu;
mod permission_rows;
mod problem_dumps;
mod purge_retry;
mod run_events;
mod server;
mod server_choice;
mod server_host;
mod server_keeper;
mod server_pace;
mod server_replies;
mod server_source;
mod server_watch;
mod setup_facts;
mod shown_zone;
mod sibling_binary;
mod state;
mod tray;
mod updater;
mod upload_policy;
mod uploads;
mod warn_limit;
mod webview_failures;
mod windows;

use std::path::PathBuf;
use std::sync::Arc;

use anyhow::Context as _;
use lifefs_capture_supervisor::HostGauges;
use lifefs_settings::DesktopSettings;
use tauri::Manager as _;
use tauri_plugin_autostart::MacosLauncher;

use crate::app_dirs::AppDirs;
pub use crate::bindings::write_bindings;
pub use crate::native_manifest::write_native_manifest;
pub use crate::state::DesktopState;

/// What this process was started to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Launch {
    /// The menu bar app.
    App,
    /// Chrome started this binary as the native messaging host.
    NativeHost,
    /// `lifefs-desktop write-bindings <path>`: writes the TypeScript command bindings and exits.
    WriteBindings { path: PathBuf },
    /// `lifefs-desktop write-native-manifest <chrome user data dir>`: writes the host manifest
    /// for this binary into that one Chrome profile and exits. `just dev` uses it.
    WriteNativeManifest { profile: PathBuf },
    /// A tool command with its path missing. The app must not start in its place.
    MissingPath { usage: &'static str },
}

impl Launch {
    #[must_use]
    pub fn from_arguments(first: Option<&str>, second: Option<&str>) -> Self {
        if lifefs_native_host::is_host_mode(first) {
            return Self::NativeHost;
        }
        match (first, second) {
            (Some("write-bindings"), Some(path)) => Self::WriteBindings {
                path: PathBuf::from(path),
            },
            (Some("write-native-manifest"), Some(profile)) => Self::WriteNativeManifest {
                profile: PathBuf::from(profile),
            },
            (Some("write-bindings"), None) => Self::MissingPath {
                usage: "lifefs-desktop write-bindings <path>",
            },
            (Some("write-native-manifest"), None) => Self::MissingPath {
                usage: "lifefs-desktop write-native-manifest <chrome user data dir>",
            },
            // Any other argv, such as `--settings general`, is the app.
            _ => Self::App,
        }
    }
}

/// Runs the menu bar app until the user quits.
///
/// # Errors
///
/// When logging cannot start or Tauri cannot build the app.
pub fn run() -> anyhow::Result<()> {
    let dirs = AppDirs::locate()?;
    telemetry::init(telemetry::TelemetryConfig {
        service: telemetry::Service::Desktop,
        service_version: env!("CARGO_PKG_VERSION"),
        log_sink: telemetry::LogSink::DailyFiles { dir: dirs.logs() },
        panic_dump_dir: Some(dirs.crash_dumps()),
    })?;
    let settings = DesktopSettings::load(&dirs.desktop_settings())
        .unwrap_or_else(|_| set_aside_unreadable(&dirs.desktop_settings()));
    let source = server_source::ServerSource::choose(&dirs, &settings.server)?;
    let server = server::ServerClient::new(source.address())?;
    let bindings = bindings::bindings();
    let builder = media_protocol::register(tauri::Builder::default());
    // Managed before the app runs: macOS may hand over the launching link before setup.
    #[cfg(target_os = "macos")]
    let builder = builder.manage(media_links::OpenedLinks::default());
    let app = builder
        // First, so a second launch hands over and exits before anything else starts.
        .plugin(tauri_plugin_single_instance::init(
            |app, arguments, _cwd| {
                tracing::info!("a second launch opened the running app");
                windows::open_for_launch(app, &arguments);
            },
        ))
        .plugin(tauri_plugin_autostart::init(
            MacosLauncher::LaunchAgent,
            None,
        ))
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_http::init())
        .manage(DesktopState::new(
            dirs,
            settings,
            source.address().clone(),
            server,
        ))
        .manage(windows::PendingMainView::default())
        .manage(windows::MainDraft::default())
        .manage(purge_retry::PurgeWake::default())
        .manage(live_calls::LiveCalls::default())
        .manage(mac_calls::MacCalls::default())
        .manage(server_watch::PollWake::default())
        .manage(tray::menu_reads::PermissionReads::default())
        .manage(permission_rows::HelperAudioAnswer::default())
        .manage(updater::Updates::default())
        .manage(local_models::ModelSetInstallRuns::default())
        .manage(server_choice::LaunchedServer::of(&source))
        .manage(meet_extension::FolderCopy::default())
        .invoke_handler(bindings.invoke_handler())
        .on_window_event(windows::on_window_event)
        .setup(move |app| {
            bindings.mount_events(app);
            // Tauri panics on a setup error, and a login item has no terminal: log it first.
            setup(app, &source).inspect_err(|error| {
                tracing::error!(exception.message = %error, "app setup failed");
            })
        })
        .build(tauri::generate_context!())
        .context("build the Tauri app")?;
    app.run(run_events::on_run_event);
    Ok(())
}

/// Keeps an unreadable settings file as `settings.json.unreadable`, so the first save of the
/// defaults does not overwrite what the user had.
fn set_aside_unreadable(file: &std::path::Path) -> DesktopSettings {
    let kept = file.with_extension("json.unreadable");
    if std::fs::rename(file, &kept).is_err() {
        log::error(
            "settings.desktop_set_aside_failed",
            "could not keep the unreadable desktop settings file",
        );
    }
    log::warn(
        "settings.desktop_unreadable",
        "the desktop settings file did not load; using defaults",
    );
    DesktopSettings::default()
}

fn install_manifest() {
    match native_manifest::install() {
        Ok(browsers) => tracing::info!(
            browser.count = browsers,
            "native messaging manifest installed"
        ),
        Err(_) => log::warn(
            "native_host.manifest_failed",
            "could not install the native messaging manifest",
        ),
    }
}

/// The host writes the same `outbox.sqlite`; SQLite's WAL lets both open it at once. The huddle
/// reader runs in this process and writes the same outbox.
fn start_drainer(app: &tauri::AppHandle) {
    let Ok(dirs) = app_dirs::AppDirs::locate() else {
        log::error(
            "outbox.open_failed",
            "no data folder, so the outbox drainer is off",
        );
        return;
    };
    let Ok(outbox) = lifefs_outbox::Outbox::open(&dirs.outbox()) else {
        log::error(
            "outbox.open_failed",
            "could not open the outbox, so the drainer is off",
        );
        return;
    };
    let outbox = Arc::new(outbox);
    let drain = Arc::new(outbox_drain::DrainControl::default());
    // The menu's Stop writes stop requests into the same file, and reads the drainer's state.
    app.manage(uploads::SharedOutbox {
        outbox: Arc::clone(&outbox),
        drain: Arc::clone(&drain),
    });
    let pauses = Arc::new(device_pauses::DevicePauses::new(Arc::clone(&outbox)));
    app.manage(Arc::clone(&pauses));
    let menu_app = app.clone();
    tauri::async_runtime::spawn(async move { pause_menu::refresh(&menu_app).await });
    #[cfg(target_os = "macos")]
    click_press::start_click_presser(Arc::clone(&outbox), lifefs_native_host::EXTENSION_ID);
    let reconcile_wake = capture::ReconcileWake::default();
    let huddle = huddle::start(app, Arc::clone(&outbox), pauses, reconcile_wake.clone());
    capture::start(app, &dirs, Arc::clone(&outbox), huddle, reconcile_wake);
    let purger = app.clone();
    let settings_reader = app.clone();
    let purge_retry = app.state::<purge_retry::PurgeWake>().waiter();
    tauri::async_runtime::spawn(media_purge::run(
        dirs.call_media(),
        dirs.desktop_jobs(),
        Arc::clone(&outbox),
        move || purger.state::<DesktopState>().server(),
        move || settings_reader.state::<DesktopState>().settings(),
        purge_retry,
    ));
    let drainer = app.clone();
    tauri::async_runtime::spawn(outbox_drain::run(app.clone(), outbox, drain, move || {
        drainer.state::<DesktopState>().server()
    }));
}

/// Lets the main window, Settings and the inspector fetch from the configured server's origin only. The address comes
/// from the environment at start, so a static capability file cannot name it.
fn allow_server_http(app: &tauri::AppHandle, base_url: &url::Url) -> tauri::Result<()> {
    let server_urls =
        serde_json::json!({ "url": format!("{}/*", base_url.origin().ascii_serialization()) });
    app.add_capability(
        tauri::ipc::CapabilityBuilder::new("server-http")
            .windows(["settings", "inspector", "main"])
            .permission_scoped(
                "http:default",
                vec![server_urls],
                Vec::<serde_json::Value>::new(),
            ),
    )
}

fn setup(
    app: &mut tauri::App,
    source: &server_source::ServerSource,
) -> Result<(), Box<dyn std::error::Error>> {
    #[cfg(target_os = "macos")]
    {
        app.set_activation_policy(tauri::ActivationPolicy::Accessory);
        windows::set_app_icon();
    }
    if updater::is_configured(app.handle()) {
        app.handle()
            .plugin(tauri_plugin_updater::Builder::new().build())?;
    }
    let handle = app.handle().clone();
    let state = handle.state::<DesktopState>();
    allow_server_http(&handle, state.server().base_url())?;
    state::apply_appearance(&handle, state.settings().appearance);
    detectors::start(&handle);
    notifications::call_notices::start(&handle, &handle.state::<detectors::DetectorFeed>());
    tauri::async_runtime::spawn(extension_call_status::run(
        handle.clone(),
        handle.state::<detectors::DetectorFeed>().inner().clone(),
        handle.state::<mac_calls::MacCalls>().follow(),
    ));
    problem_dumps::start(&handle);
    notifications::initialize(&handle);
    tray::install(&handle, menu_actions::run)?;
    let zone_read = shown_zone::show_cached(&handle);
    match source {
        server_source::ServerSource::External(_) => {}
        server_source::ServerSource::Own(own) => server_keeper::start(&handle, own),
    }
    // A dev build would point every browser at the debug binary and take events from the
    // installed app, so only a release build writes the manifest.
    if cfg!(debug_assertions) {
        tracing::info!("dev build: native messaging manifest not installed");
    } else {
        install_manifest();
    }
    meet_extension::start(&handle);
    notifications::clicks::route(&handle);
    notifications::reminders::start(&handle);
    tauri::async_runtime::spawn(server_watch::run(handle.clone(), zone_read));
    live_calls::start_watch(&handle);
    call_stop::owed_stops::start(&handle);
    call_stop::mac_sessions::start(&handle);
    start_drainer(&handle);
    // After the drainer, which starts the capture supervisor whose helpers the sampler reads.
    // With call audio off the book stays empty.
    let host_gauges = handle
        .try_state::<Arc<capture::CaptureDriver>>()
        .map_or_else(HostGauges::default, |driver| driver.host_gauges());
    host_metrics::start(&handle, host_gauges);
    jobs::start(&handle);
    permission_rows::start(&handle);
    tauri::async_runtime::spawn(tray::menu_reads::run_permission_reads(handle.clone()));
    capture::ask_screen_recording_at_launch(&handle);
    let arguments: Vec<String> = std::env::args().collect();
    match windows::requested_pane(&arguments) {
        Some(pane) => windows::open_settings(&handle, pane),
        None => setup_facts::open_when_not_ready(&handle),
    }
    updater::start(&handle);
    Ok(())
}
