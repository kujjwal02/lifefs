//! The server's reply and request types, generated from the `openapi.json` components by typify
//! in `build.rs` (decisions 80 and 85). A server change that renames a field changes
//! `openapi.json`, and the desktop then fails to compile where it reads the old name.

#![allow(
    clippy::all,
    clippy::pedantic,
    clippy::wildcard_enum_match_arm,
    clippy::indexing_slicing,
    dead_code,
    reason = "typify's output, not ours: it writes every component, and the desktop reads some"
)]

include!(concat!(env!("OUT_DIR"), "/server_replies.rs"));
