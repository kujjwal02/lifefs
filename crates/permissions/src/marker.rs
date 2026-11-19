use crate::Error;
use crate::status::Permission;
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    path::Path,
};

const MAX_BYTES: u64 = 1024;

pub(super) fn read(path: &Path) -> Result<Vec<Permission>, Error> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if !metadata.is_file() || metadata.len() > MAX_BYTES => {
            return Err(Error::Marker);
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(vec![]),
        Err(_) => return Err(Error::Marker),
        Ok(_) => {}
    }
    let mut bytes = Vec::new();
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = options.open(path).map_err(|_| Error::Marker)?;
    if !file.metadata().map_err(|_| Error::Marker)?.is_file() {
        return Err(Error::Marker);
    }
    file.take(MAX_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| Error::Marker)?;
    if bytes.len() > usize::try_from(MAX_BYTES).map_err(|_| Error::Marker)? {
        return Err(Error::Marker);
    }
    let permissions: Vec<Permission> = serde_json::from_slice(&bytes).map_err(|_| Error::Marker)?;
    if permissions.len() > Permission::ALL.len() {
        return Err(Error::Marker);
    }
    Ok(permissions)
}

pub(super) fn record(
    path: &Path,
    mut previous: Vec<Permission>,
    permission: Permission,
) -> Result<(), Error> {
    let parent = path.parent().ok_or(Error::Marker)?;
    // The engine owns creation of the root. Refuse symlink/non-private parents.
    let metadata = fs::symlink_metadata(parent).map_err(|_| Error::Marker)?;
    if !metadata.is_dir() {
        return Err(Error::Marker);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if metadata.permissions().mode() & 0o077 != 0 {
            return Err(Error::Marker);
        }
    }
    if !previous.contains(&permission) {
        previous.push(permission);
    }
    let bytes = serde_json::to_vec(&previous).map_err(|_| Error::Marker)?;
    let mut file = tempfile::NamedTempFile::new_in(parent).map_err(|_| Error::Marker)?;
    // NamedTempFile is created exclusively with 0600 on Unix.
    file.write_all(&bytes).map_err(|_| Error::Marker)?;
    file.as_file().sync_all().map_err(|_| Error::Marker)?;
    file.persist(path).map_err(|_| Error::Marker)?;
    File::open(parent)
        .and_then(|directory| directory.sync_all())
        .map_err(|_| Error::Marker)
}
