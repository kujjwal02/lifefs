//! The per-install key of the call ids capture lines carry (decision 78). A line that leaves the
//! Mac names a call by an HMAC-SHA256 of its call key, never by the Meet code or the huddle id.
//! The key stays in the app data folder, so the backend can join one call's lines but cannot test
//! a guessed code against them.

use std::io::{Error, ErrorKind, Write as _};
use std::path::Path;

use hmac::{Hmac, KeyInit as _, Mac as _};
use sha2::Sha256;

use crate::private_file;

const KEY_FILE_NAME: &str = "call-log-key";
/// SHA-256's block size: HMAC uses a key of this length as it is.
const KEY_BYTES: usize = 64;
/// The id is the MAC's first 16 bytes, one `u128`, as hex: no two calls of one install meet in
/// 2^64 ids.
const LOG_ID_BYTES: usize = 16;

#[derive(Debug, thiserror::Error)]
pub enum CallLogKeyError {
    #[error("could not make a random call log key: {0}")]
    Random(getrandom::Error),
}

/// Turns a call key into the id a log line carries.
#[derive(Clone)]
pub struct CallLogKey {
    mac: Hmac<Sha256>,
}

impl CallLogKey {
    /// Reads the key in `data_dir`, or makes it on first use. Two processes that make it at once
    /// agree on one: the first to link its file wins and the other reads that one. A damaged key
    /// file is replaced. A key file that cannot be read or written gives a key for this process
    /// alone: its lines then join no other process's lines, but they still never name the call.
    ///
    /// # Errors
    ///
    /// Fails when the system gives no random bytes.
    pub fn load_or_create(data_dir: &Path) -> Result<Self, CallLogKeyError> {
        let key = match stored_key(data_dir) {
            Ok(key) => key,
            Err(error) => {
                tracing::warn!(exception.message = %error, "the call log key is for this process only");
                random_key()?
            }
        };
        Ok(Self {
            mac: Hmac::<Sha256>::new(&key.into()),
        })
    }

    /// The id the lines about `call_key` carry as `call.id`: 32 lowercase hex characters.
    #[must_use]
    pub fn log_id(&self, call_key: &str) -> String {
        let mut mac = self.mac.clone();
        mac.update(call_key.as_bytes());
        let head = mac
            .finalize()
            .into_bytes()
            .iter()
            .take(LOG_ID_BYTES)
            .fold(0_u128, |head, byte| (head << 8) | u128::from(*byte));
        format!("{head:032x}")
    }
}

fn random_key() -> Result<[u8; KEY_BYTES], CallLogKeyError> {
    let mut key = [0_u8; KEY_BYTES];
    getrandom::fill(&mut key).map_err(CallLogKeyError::Random)?;
    Ok(key)
}

fn stored_key(data_dir: &Path) -> std::io::Result<[u8; KEY_BYTES]> {
    let path = data_dir.join(KEY_FILE_NAME);
    match read_key(&path) {
        Ok(Some(key)) => return Ok(key),
        Ok(None) => {}
        // The damaged file goes first, so the new key still links only if no other process
        // linked one in the meantime.
        Err(error) if error.kind() == ErrorKind::InvalidData => {
            tracing::warn!("the call log key file was damaged, so a new key replaces it");
            match std::fs::remove_file(&path) {
                Ok(()) => {}
                Err(error) if error.kind() == ErrorKind::NotFound => {}
                Err(error) => return Err(error),
            }
        }
        Err(error) => return Err(error),
    }
    let key = random_key().map_err(Error::other)?;
    private_file::create_folder(data_dir)?;
    // The key is written whole to a private temp file and linked only if no file exists, so a
    // crash never leaves half a key and two processes that start together agree on one.
    let mut temp = tempfile::NamedTempFile::new_in(data_dir)?;
    temp.write_all(&key)?;
    temp.as_file().sync_all()?;
    match temp.persist_noclobber(&path) {
        Ok(_) => Ok(key),
        Err(error) if error.error.kind() == ErrorKind::AlreadyExists => read_key(&path)?
            .ok_or_else(|| Error::new(ErrorKind::NotFound, "the call log key went away")),
        Err(error) => Err(error.error),
    }
}

/// `None` when no key file exists yet.
fn read_key(path: &Path) -> std::io::Result<Option<[u8; KEY_BYTES]>> {
    match std::fs::read(path) {
        Ok(bytes) => <[u8; KEY_BYTES]>::try_from(bytes.as_slice())
            .map(Some)
            .map_err(|_| Error::new(ErrorKind::InvalidData, "the call log key file is damaged")),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}
