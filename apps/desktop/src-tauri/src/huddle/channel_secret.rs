//! The secret that keys the huddle cursor's channel key. It is random, made once, and kept in the
//! app data folder with owner-only access. It never goes to the server, so the channel key the
//! server holds cannot be tested against a list of channel or DM names (decision 54).

use std::io::{Read as _, Write as _};
use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;

use lifefs_huddle_captions::{CHANNEL_SECRET_LEN, ChannelKeys};
use tempfile::NamedTempFile;

const SECRET_FILE: &str = "huddle-channel-secret";
const OWNER_ONLY: u32 = 0o600;

#[derive(Debug, thiserror::Error)]
pub enum ChannelSecretError {
    #[error("could not read or write the huddle channel secret: {0}")]
    Io(#[from] std::io::Error),
    #[error("could not make a random huddle channel secret: {0}")]
    Random(getrandom::Error),
    #[error("the huddle channel secret file is damaged: {0}")]
    Damaged(#[from] lifefs_huddle_captions::BadChannelSecret),
}

/// Reads the secret in `data_dir`, or makes it on first use. A damaged file is an error and is
/// never overwritten: the huddle cannot resume across a restart until the file is removed.
///
/// # Errors
///
/// `ChannelSecretError` when the file cannot be read or written, or has the wrong size.
pub fn load_or_create(data_dir: &Path) -> Result<ChannelKeys, ChannelSecretError> {
    let path = data_dir.join(SECRET_FILE);
    let mut secret = [0_u8; CHANNEL_SECRET_LEN];
    getrandom::fill(&mut secret).map_err(ChannelSecretError::Random)?;
    // The secret is written whole to a private temp file, then linked into place only if no file
    // exists, so a crash never leaves a half-written secret and two starts agree.
    let mut temp = NamedTempFile::new_in(data_dir)?;
    temp.write_all(&secret)?;
    temp.as_file().sync_all()?;
    match temp.persist_noclobber(&path) {
        Ok(_) => Ok(ChannelKeys::from_secret(&secret)?),
        Err(error) if error.error.kind() == std::io::ErrorKind::AlreadyExists => {
            // A file that someone loosened is tightened before it is read.
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(OWNER_ONLY))?;
            let mut stored = Vec::new();
            std::fs::File::open(&path)?.read_to_end(&mut stored)?;
            Ok(ChannelKeys::from_secret(&stored)?)
        }
        Err(error) => Err(error.error.into()),
    }
}
