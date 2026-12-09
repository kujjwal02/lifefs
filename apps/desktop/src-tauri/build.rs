#![allow(
    clippy::expect_used,
    clippy::panic,
    reason = "a build script reports a failure by panicking; no caller takes an error"
)]

use std::collections::BTreeSet;
use std::path::PathBuf;

use lifefs_core::reminder::{RecordingState, ReminderStage};
use lifefs_core::{ClosedSet, JobKind, JobState, SourceKind};
use serde_json::{Map, Value, json};

/// Every command the webviews may call. Listing them makes Tauri check each call against the
/// window's capability, so a window reaches only the commands its capability file grants.
const COMMANDS: &[&str] = &[
    "server_connection",
    "desktop_preferences",
    "set_appearance",
    "set_notify_note_ready",
    "set_remind_calendar_events",
    "set_media_retention_days",
    "set_media_video_purge_without_drive_copy",
    "set_meet_hide_captions",
    "set_slack_auto_start_captions",
    "set_call_language",
    "call_language_route",
    "set_open_at_login",
    "open_settings",
    "open_settings_row",
    "open_main_view",
    "take_pending_main_view",
    "choose_notes_folder",
    "write_debug_bundle",
    "set_device_pause",
    "paused_device_sources",
    "permission_rows",
    "request_permission",
    "local_models",
    "install_local_models",
    "list_call_jobs",
    "requeue_call_job",
    "retry_media_purge",
    "restore_call_media",
    "open_drive_copy",
    "open_google_consent",
    "open_google_cloud_credentials",
    "report_webview_failure",
    "set_main_window_draft",
    "extension_status",
    "extension_install_route",
    "reveal_extension_folder",
    "open_chrome_extensions",
    "setup_facts",
    "server_choice",
    "set_server_choice",
    "setup_server_facts",
    "reveal_logs_folder",
    "check_for_updates",
    "note_template_row",
    "open_note_template",
];

/// The server's API description, which `just check` keeps equal to what the server's routes
/// produce. The reply types are generated from it on every build, so they cannot drift from it.
const OPENAPI: &str = "../../../openapi.json";

fn main() {
    // `write-bindings` checks this list against the registered commands, so the two cannot drift.
    println!("cargo:rustc-env=LIFEFS_ACL_COMMANDS={}", COMMANDS.join(","));
    write_server_replies();
    tauri_build::try_build(
        tauri_build::Attributes::new()
            .app_manifest(tauri_build::AppManifest::new().commands(COMMANDS)),
    )
    .expect("the Tauri build step failed");
}

/// Writes `server_replies.rs` to `OUT_DIR`: one Rust type per `openapi.json` component
/// (decision 85).
fn write_server_replies() {
    println!("cargo:rerun-if-changed={OPENAPI}");
    let text = std::fs::read_to_string(OPENAPI).expect("openapi.json is readable");
    let mut openapi: Value = serde_json::from_str(&text).expect("openapi.json is JSON");
    let schemas = openapi
        .pointer_mut("/components/schemas")
        .and_then(Value::as_object_mut)
        .expect("openapi.json has components.schemas");
    let closed_sets = closed_sets();
    for schema in schemas.values_mut() {
        mark_native_types(schema, &closed_sets);
    }
    let definitions: Vec<(String, schemars08::schema::Schema)> = schemas
        .iter()
        .map(|(name, schema)| {
            let schema = serde_json::from_value(schema.clone())
                .unwrap_or_else(|error| panic!("component {name} is not a JSON schema: {error}"));
            (name.clone(), schema)
        })
        .collect();
    let mut settings = typify::TypeSpaceSettings::default();
    settings
        .with_crate("jiff", typify::CrateVers::Any, None)
        .with_crate("lifefs-core", typify::CrateVers::Any, None);
    let mut types = typify::TypeSpace::new(&settings);
    types
        .add_ref_types(definitions)
        .expect("typify takes every openapi.json component");
    let code = types.to_stream().expect("typify renders the types");
    let out = PathBuf::from(std::env::var_os("OUT_DIR").expect("cargo sets OUT_DIR"));
    std::fs::write(out.join("server_replies.rs"), code.to_string()).expect("OUT_DIR is writable");
}

/// The core closed sets the server writes as string enums, by their wire names. A reply field
/// that lists exactly these names, in any order, becomes the core type, so the desktop matches on
/// one type.
fn closed_sets() -> Vec<(&'static str, BTreeSet<&'static str>)> {
    fn names<T: ClosedSet>() -> BTreeSet<&'static str> {
        T::VARIANTS.iter().map(|variant| variant.as_str()).collect()
    }
    vec![
        ("lifefs_core::SourceKind", names::<SourceKind>()),
        ("lifefs_core::JobKind", names::<JobKind>()),
        ("lifefs_core::JobState", names::<JobState>()),
        (
            "lifefs_core::reminder::ReminderStage",
            names::<ReminderStage>(),
        ),
        (
            "lifefs_core::reminder::RecordingState",
            names::<RecordingState>(),
        ),
    ]
}

/// Marks the schemas that stand for a type the desktop already has, through typify's
/// `x-rust-type` extension: a UTC time is a `jiff::Timestamp` and a core closed set its core
/// type. A UUID stays a `String`: the desktop passes ids through and never parses them.
fn mark_native_types(schema: &mut Value, closed_sets: &[(&'static str, BTreeSet<&'static str>)]) {
    match schema {
        Value::Object(object) => {
            mark_object(object, closed_sets);
            for child in object.values_mut() {
                mark_native_types(child, closed_sets);
            }
        }
        Value::Array(items) => {
            for item in items {
                mark_native_types(item, closed_sets);
            }
        }
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => {}
    }
}

fn mark_object(
    object: &mut Map<String, Value>,
    closed_sets: &[(&'static str, BTreeSet<&'static str>)],
) {
    match object.get("format").and_then(Value::as_str) {
        Some("date-time") => {
            object.insert("x-rust-type".into(), rust_type("jiff", "jiff::Timestamp"));
        }
        Some("uuid") => {
            object.remove("format");
        }
        _ => {}
    }
    let names: Option<BTreeSet<&str>> = object
        .get("enum")
        .and_then(Value::as_array)
        .and_then(|names| names.iter().map(Value::as_str).collect());
    if let Some(names) = names
        && let Some((path, _)) = closed_sets.iter().find(|(_, known)| *known == names)
    {
        object.insert("x-rust-type".into(), rust_type("lifefs-core", path));
    }
}

fn rust_type(crate_name: &str, path: &str) -> Value {
    json!({ "crate": crate_name, "version": "*", "path": path })
}
