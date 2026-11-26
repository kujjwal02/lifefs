//! One file per command. `registry.rs` lists them.

pub(crate) mod agents_check;
pub(crate) mod backup;
pub(crate) mod check_quotes;
pub(crate) mod debug_journey;
pub(crate) mod debug_timeline;
pub(crate) mod import_mc;
pub(crate) mod jobs;
pub(crate) mod mcp;
pub(crate) mod media_replay;
pub(crate) mod meetings;
pub(crate) mod meetings_library;
pub(crate) mod note_export;
pub(crate) mod observations_stats;
pub(crate) mod reprocess;
pub(crate) mod retry;
pub(crate) mod search;
pub(crate) mod secrets_init_key;
pub(crate) mod secrets_set;
pub(crate) mod sources;
pub(crate) mod sources_pull;
pub(crate) mod sources_sign_in;
pub(crate) mod tokens_issue;
pub(crate) mod tokens_list;
pub(crate) mod tokens_revoke;
pub(crate) mod transcribe;
