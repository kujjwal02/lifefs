//! The wire contract between the server's speech-to-text proxy route and the desktop's Deepgram
//! client.

/// Set on every proxy reply that came from Deepgram, whatever its status. The server's own
/// refusals use 401, 403, 409 and 429 too, and each needs another fix, so the client reads this
/// header to tell who answered.
pub const UPSTREAM_HEADER: &str = "lifefs-upstream";
