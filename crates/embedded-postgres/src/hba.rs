//! `pg_hba.conf`. `postgresql_embedded` runs initdb with `--auth=password`, which sends the
//! password in clear text, if only over loopback. initdb stores the password as SCRAM, so the
//! rules can ask for SCRAM instead.

use std::io::Write as _;
use std::path::Path;

const HBA_FILE_NAME: &str = "pg_hba.conf";
const CLEAR_TEXT_METHOD: &str = "password";
const SCRAM_METHOD: &str = "scram-sha-256";

/// Makes every rule that asks for a clear-text password ask for SCRAM. Comment lines and rules
/// with another method stay as they are. A file already changed is left alone.
///
/// # Errors
///
/// When the file cannot be read or written.
pub(crate) fn require_scram(data_dir: &Path) -> std::io::Result<()> {
    let path = data_dir.join(HBA_FILE_NAME);
    let text = std::fs::read_to_string(&path)?;
    let mut is_changed = false;
    let lines: Vec<String> = text
        .lines()
        .map(|line| {
            let is_rule = !line.trim_start().starts_with('#');
            match line.trim_end().strip_suffix(CLEAR_TEXT_METHOD) {
                Some(rest) if is_rule && rest.ends_with(char::is_whitespace) => {
                    is_changed = true;
                    format!("{rest}{SCRAM_METHOD}")
                }
                Some(_) | None => line.to_owned(),
            }
        })
        .collect();
    if !is_changed {
        return Ok(());
    }
    let staged = path.with_extension("conf.staged");
    let mut file = std::fs::File::create(&staged)?;
    file.write_all((lines.join("\n") + "\n").as_bytes())?;
    // initdb made the file owner-only; the new one keeps that.
    file.set_permissions(std::fs::metadata(&path)?.permissions())?;
    // On disk before the rename, so a power loss leaves the old file or the whole new one.
    file.sync_all()?;
    std::fs::rename(&staged, &path)
}
