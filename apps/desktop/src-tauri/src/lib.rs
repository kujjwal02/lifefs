//! The lifefs desktop app: a menu bar app with a native menu, a Settings window, notifications,
//! a signed updater, the login item, the native messaging manifest and the outbox drainer. The
//! menu stores nothing: every row is a server read or the source pauses on this Mac.

pub mod app_dirs;
mod ask_turns;
mod bundle;
mod call_folder_file;
mod call_job_watch;
mod call_jobs;
mod call_route;
mod call_stop;
mod capture;
#[cfg(target_os = "macos")]
mod click_press;
mod commands;
mod device_pauses;
mod drive_copy;
pub mod host_mode;
mod huddle;
mod job_host;
mod job_watch;
mod jobs;
mod live_calls;
mod local_models;
mod log;
mod main_view_ids;
// macOS alone hands the app a URL of a registered scheme (`RunEvent::Opened`).
#[cfg(target_os = "macos")]
mod media_links;
mod media_protocol;
mod media_purge;
mod menu_actions;
mod native_manifest;
mod notifications;
pub mod outbox_drain;
mod pause_menu;
mod permission_rows;
mod purge_retry;
mod run_events;
mod server;
mod server_choice;
mod server_host;
mod server_keeper;
mod server_replies;
mod server_source;
mod server_watch;
mod setup_facts;
mod sibling_binary;
mod state;
mod tray;
mod updater;
mod upload_policy;
mod uploads;
mod warn_limit;
mod webview_failures;
mod windows;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::Context as _;
use lifefs_settings::DesktopSettings;
use specta_typescript::Typescript;
use tauri::Manager as _;
use tauri_plugin_autostart::MacosLauncher;
use tauri_specta::{collect_commands, collect_events};

use crate::app_dirs::AppDirs;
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

fn bindings() -> tauri_specta::Builder<tauri::Wry> {
    tauri_specta::Builder::<tauri::Wry>::new()
        .commands(collect_commands![
            commands::server_connection,
            commands::desktop_preferences,
            commands::set_appearance,
            commands::set_notify_note_ready,
            commands::set_remind_calendar_events,
            commands::set_media_retention_days,
            commands::set_call_language,
            commands::set_open_at_login,
            commands::open_settings,
            commands::take_pending_main_view,
            commands::choose_notes_folder,
            server_source::server_in_use,
            bundle::write_debug_bundle,
            pause_menu::set_device_pause,
            pause_menu::paused_device_sources,
            permission_rows::permission_rows,
            permission_rows::request_permission,
            local_models::local_models,
            local_models::install_local_models,
            call_jobs::list_call_jobs,
            call_jobs::requeue_call_job,
            purge_retry::retry_media_purge,
            media_purge::restore::restore_call_media,
            drive_copy::open_drive_copy,
            call_route::call_language_route,
            webview_failures::report_webview_failure,
            windows::main_draft::set_main_window_draft,
            setup_facts::extension_status::extension_status,
            setup_facts::extension_status::extension_install_route,
            setup_facts::extension_status::reveal_extension_folder,
            setup_facts::setup_facts,
            server_choice::server_choice,
            server_choice::set_server_choice,
        ])
        .events(collect_events![
            state::AppearanceChanged,
            windows::ShowSettingsPane,
            windows::ShowInspectorJob,
            windows::ShowMainView,
        ])
}

/// Writes the TypeScript bindings to `path`. `just check` writes them to
/// `.scratch/check-gen/bindings/` and fails on a diff with the committed
/// `apps/desktop/src/gen/bindings.ts`.
///
/// # Errors
///
/// When the file cannot be written.
pub fn write_bindings(path: &Path) -> anyhow::Result<()> {
    bindings()
        .export(
            Typescript::default()
                .header("// Generated by `lifefs-desktop write-bindings`. Do not edit.\n"),
            path,
        )
        .with_context(|| format!("export to {}", path.display()))?;
    let written =
        std::fs::read_to_string(path).with_context(|| format!("read back {}", path.display()))?;
    check_acl_commands(&written)
}

/// Fails when `build.rs` COMMANDS and the registered commands differ. A command missing from
/// COMMANDS skips Tauri's capability check, so a window could call it without a grant.
fn check_acl_commands(bindings_text: &str) -> anyhow::Result<()> {
    let listed: std::collections::BTreeSet<&str> = env!("LIFEFS_ACL_COMMANDS").split(',').collect();
    let registered: std::collections::BTreeSet<&str> = bindings_text
        .split("__TAURI_INVOKE<")
        .skip(1)
        .filter_map(|after| {
            let call = after.lines().next()?;
            let name = call.split_once(">(\"")?.1;
            name.split_once('"').map(|(name, _)| name)
        })
        .collect();
    let unlisted: Vec<&str> = registered.difference(&listed).copied().collect();
    let unregistered: Vec<&str> = listed.difference(&registered).copied().collect();
    anyhow::ensure!(
        unlisted.is_empty() && unregistered.is_empty(),
        "build.rs COMMANDS and the registered commands differ: add {unlisted:?} to COMMANDS, \
         remove {unregistered:?} from it"
    );
    Ok(())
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
    let bindings = bindings();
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
        .manage(source.in_use())
        .manage(windows::PendingMainView::default())
        .manage(windows::MainDraft::default())
        .manage(purge_retry::PurgeWake::default())
        .manage(live_calls::LiveCalls::default())
        .manage(permission_rows::HelperAudioAnswer::default())
        .manage(updater::Updates::default())
        .manage(local_models::ModelSetInstallRuns::default())
        .manage(server_choice::LaunchedServer::of(&source))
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
    let huddle = huddle::start(app, Arc::clone(&outbox), pauses);
    capture::start(app, &dirs, Arc::clone(&outbox), huddle);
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
    tauri::async_runtime::spawn(outbox_drain::run(outbox, drain, move || {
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
    app.set_activation_policy(tauri::ActivationPolicy::Accessory);
    if updater::is_configured(app.handle()) {
        app.handle()
            .plugin(tauri_plugin_updater::Builder::new().build())?;
    }
    let handle = app.handle().clone();
    let state = handle.state::<DesktopState>();
    allow_server_http(&handle, state.server().base_url())?;
    state::apply_appearance(&handle, state.settings().appearance);
    notifications::initialize(&handle);
    tray::install(&handle, menu_actions::run)?;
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
    notifications::clicks::route(&handle);
    notifications::reminders::start(&handle);
    tauri::async_runtime::spawn(server_watch::run(handle.clone()));
    tauri::async_runtime::spawn(live_calls::run(handle.clone()));
    start_drainer(&handle);
    jobs::start(&handle);
    permission_rows::start(&handle);
    setup_facts::open_when_not_ready(&handle);
    updater::start(&handle);
    Ok(())
}
