//! The two tokens of each remote server the user chose in Settings, kept as owner-only files in
//! one folder per server under the app's `remote-servers` folder. The app reads them back
//! through `TokenStore::Folder`, as it reads the tokens of a server named in
//! `LIFEFS_SERVER_URL`. No log line or argument holds them.
//!
//! A folder belongs to one server address, so a save for a new server never changes the tokens a
//! running launch reads for its own server. A save writes both files into a new folder and
//! renames the folder into place: a reader finds both new tokens or both old ones.

use std::path::Path;

use lifefs_device_token::{DeviceToken, DeviceTokenFile};

use super::TokenFile;
use super::token_file::{ReadToken, TokenStore};

fn write_token(folder: &Path, file: TokenFile, token: &DeviceToken) -> std::io::Result<()> {
    // `create_new` makes the file mode 0600 and syncs it.
    DeviceTokenFile::at(folder.join(file.file_name())).create_new(token.reveal())
}

/// Stores both tokens in `server_folder`, replacing any stored there before, and removes the
/// folders of other servers except `launch_folder`, which the running app still reads. The root
/// `remote_servers` is made 0700 when missing. A failure leaves the old folder as it was.
///
/// # Errors
///
/// The error of the first step that failed.
pub fn store_remote_tokens(
    remote_servers: &Path,
    server_folder: &Path,
    launch_folder: Option<&Path>,
    device: &DeviceToken,
    main_window: &DeviceToken,
) -> std::io::Result<()> {
    use std::os::unix::fs::DirBuilderExt as _;
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(remote_servers)?;
    // A temporary folder is mode 0700 and removes itself when this function fails.
    let staged = tempfile::Builder::new()
        .prefix(".saving-")
        .tempdir_in(remote_servers)?;
    write_token(staged.path(), TokenFile::Device, device)?;
    write_token(staged.path(), TokenFile::MainWindow, main_window)?;
    match std::fs::remove_dir_all(server_folder) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => return Err(error),
        Ok(()) | Err(_) => {}
    }
    std::fs::rename(staged.keep(), server_folder)?;
    forget_other_servers(remote_servers, &[Some(server_folder), launch_folder])
}

/// Removes every folder in `remote_servers` that is not in `kept`.
fn forget_other_servers(remote_servers: &Path, kept: &[Option<&Path>]) -> std::io::Result<()> {
    let entries = match std::fs::read_dir(remote_servers) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        other => other?,
    };
    for entry in entries {
        let path = entry?.path();
        if !kept.contains(&Some(path.as_path())) {
            std::fs::remove_dir_all(path)?;
        }
    }
    Ok(())
}

/// Removes the tokens of every remote server except `launch_folder`, which the running app
/// still reads and a later save removes. Nothing there counts as removed.
///
/// # Errors
///
/// The error of the first removal that failed.
pub fn forget_remote_tokens(
    remote_servers: &Path,
    launch_folder: Option<&Path>,
) -> std::io::Result<()> {
    forget_other_servers(remote_servers, &[launch_folder])
}

/// Whether both token files are in `server_folder` and usable.
#[must_use]
pub fn holds_both_remote_tokens(server_folder: &Path) -> bool {
    let store = TokenStore::Folder(Some(server_folder.to_path_buf()));
    [TokenFile::Device, TokenFile::MainWindow]
        .into_iter()
        .all(|file| ReadToken::read(file, &store).token.is_ok())
}
