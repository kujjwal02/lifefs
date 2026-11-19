//! The secret that keys the huddle cursor's channel key. It is random, made once, and kept in the
//! app data folder with owner-only access. It never goes to the server, so the channel key the
//! server holds cannot be tested against a list of channel or DM names (decision 54).

use std::io::{Read as _, Write as _};
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};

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
}

#[must_use]
pub fn secret_path(data_dir: &Path) -> PathBuf {
    data_dir.join(SECRET_FILE)
}

/// Reads the secret in `data_dir`, or makes it on first use. A file of the wrong size is moved
/// aside as `huddle-channel-secret.damaged-<UTC stamp>` and a new secret replaces it, so only the
/// resume of the huddle open now is lost.
///
/// # Errors
///
/// `ChannelSecretError` when the file cannot be read, moved or written (permissions, disk).
pub fn load_or_create(data_dir: &Path) -> Result<ChannelKeys, ChannelSecretError> {
    let path = secret_path(data_dir);
    if let Some(keys) = read_or_create(data_dir, &path)? {
        return Ok(keys);
    }
    move_aside(data_dir, &path)?;
    read_or_create(data_dir, &path)?.ok_or_else(|| {
        ChannelSecretError::Io(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "the huddle channel secret is damaged again after it was replaced",
        ))
    })
}

/// `None` when the file exists with the wrong size.
fn read_or_create(data_dir: &Path, path: &Path) -> Result<Option<ChannelKeys>, ChannelSecretError> {
    let mut secret = [0_u8; CHANNEL_SECRET_LEN];
    getrandom::fill(&mut secret).map_err(ChannelSecretError::Random)?;
    // The secret is written whole to a private temp file, then linked into place only if no file
    // exists, so a crash never leaves a half-written secret and two starts agree.
    let mut temp = NamedTempFile::new_in(data_dir)?;
    temp.write_all(&secret)?;
    temp.as_file().sync_all()?;
    match temp.persist_noclobber(path) {
        Ok(_) => Ok(ChannelKeys::from_secret(&secret).ok()),
        Err(error) if error.error.kind() == std::io::ErrorKind::AlreadyExists => {
            // A file that someone loosened is tightened before it is read.
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(OWNER_ONLY))?;
            let mut stored = Vec::new();
            std::fs::File::open(path)?.read_to_end(&mut stored)?;
            Ok(ChannelKeys::from_secret(&stored).ok())
        }
        Err(error) => Err(error.error.into()),
    }
}

fn move_aside(data_dir: &Path, path: &Path) -> Result<(), ChannelSecretError> {
    let stamp = jiff::Timestamp::now().strftime("%Y%m%dT%H%M%SZ");
    let aside = data_dir.join(format!("{SECRET_FILE}.damaged-{stamp}"));
    std::fs::rename(path, &aside)?;
    crate::log::warn(
        "huddle.channel_secret_replaced",
        "the huddle channel secret was damaged; it was moved aside and a new one made",
    );
    Ok(())
}
