//! Safe calls to the macOS accessibility API: find a running app, walk its windows' elements,
//! read their attributes, and press them. The huddle caption reader and the `lifefs-ax` test tool
//! both read Slack through it, so every unsafe accessibility call lives in this one crate.
//! On other systems the crate is empty.

#[cfg(target_os = "macos")]
mod mac;

#[cfg(target_os = "macos")]
pub use mac::{
    AttributeValue, AxFailure, Element, RunningApp, ask_for_trust, is_trusted, running_app,
    running_app_at,
};
