//! The superuser password: random on the first run, then read from an owner-only file. initdb
//! stores it, so every later start must present the same text.

use std::fs::Permissions;
use std::io::Write as _;
use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;

const PASSWORD_BYTE_COUNT: usize = 32;
const OWNER_ONLY: u32 = 0o600;

/// Reads the password at `path`, or writes a new one there when the file is missing.
///
/// # Errors
///
/// When the file cannot be read or written, has a mode other than 0600, or the random source
/// fails.
pub(crate) fn read_or_create(path: &Path) -> std::io::Result<String> {
    match std::fs::read_to_string(path) {
        Ok(text) => {
            let mode = std::fs::metadata(path)?.permissions().mode() & 0o777;
            if mode != OWNER_ONLY {
                return Err(std::io::Error::other(format!(
                    "{} has mode {mode:o}; it must be 600",
                    path.display()
                )));
            }
            Ok(text.trim().to_owned())
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => create(path),
        Err(error) => Err(error),
    }
}

fn create(path: &Path) -> std::io::Result<String> {
    let mut secret = [0_u8; PASSWORD_BYTE_COUNT];
    getrandom::fill(&mut secret).map_err(|error| std::io::Error::other(error.to_string()))?;
    // Hex needs no escaping in a database URL or in initdb's password file.
    let password: String = secret
        .iter()
        .flat_map(|byte| [byte >> 4, byte & 0x0f])
        .filter_map(|nibble| char::from_digit(u32::from(nibble), 16))
        .collect();
    let folder = path.parent().unwrap_or_else(|| Path::new("."));
    std::fs::create_dir_all(folder)?;
    let mut staged = tempfile::Builder::new()
        .prefix(".lifefs-postgres-password-")
        .permissions(Permissions::from_mode(OWNER_ONLY))
        .tempfile_in(folder)?;
    staged.write_all(password.as_bytes())?;
    staged.as_file().sync_all()?;
    // Never replaces a file: the stored password would no longer match it.
    staged
        .persist_noclobber(path)
        .map_err(|error| error.error)?;
    Ok(password)
}
