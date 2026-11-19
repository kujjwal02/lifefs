//! What happens to a call's media files after the call: the Drive archive and the purge of local
//! files (decision D2).

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Call media retention. Every switch starts off, so a new install deletes nothing.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, default)]
pub struct MediaSettings {
    /// On: 90 days after a call, the server marks its media due for purge when Drive holds a
    /// verified copy, and the desktop then deletes the local files. Off: nothing is marked.
    pub purge_enabled: bool,
    /// Uploads finalized call media to Google Drive. Starts off: the upload sends call audio and
    /// video to Google, and that needs the owner's consent.
    pub archive_enabled: bool,
}
