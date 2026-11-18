//! The S0 backup layout (cutover stage 0): `mc/` (an APFS clone of the data folder), one
//! `mc-jobs-<UTC date>.sqlite` copy in rollback-journal mode, and `counts.json`.
//!
//! The importer reads a backup, never the live folder: the live job store runs in WAL mode, and
//! even a read-only WAL reader writes read marks into the `-shm` file.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::error::ImportError;

pub(crate) struct McBackup {
    /// The data folder clone.
    pub data_dir: PathBuf,
    pub jobs_db: PathBuf,
    pub counts_file: PathBuf,
}

impl McBackup {
    pub(crate) async fn locate(dir: &Path) -> Result<Self, ImportError> {
        let data_dir = dir.join("mc");
        let counts_file = dir.join("counts.json");
        for (path, what) in [(&data_dir, "mc/ folder"), (&counts_file, "counts.json")] {
            if !crate::files::exists(path).await? {
                return Err(ImportError::BackupLayout {
                    dir: dir.to_owned(),
                    missing: what,
                });
            }
        }
        let jobs_dbs: Vec<String> = crate::files::names_in(dir)
            .await?
            .into_iter()
            .filter(|name| name.starts_with("mc-jobs-") && name.ends_with(".sqlite"))
            .collect();
        let [jobs_db] = jobs_dbs.as_slice() else {
            return Err(ImportError::JobsCopyCount {
                dir: dir.to_owned(),
                found: jobs_dbs,
            });
        };
        Ok(Self {
            jobs_db: dir.join(jobs_db),
            data_dir,
            counts_file,
        })
    }
}

/// Counts by dotted path, such as `meet.lines_by_kind.caption`. The expected side comes from
/// `counts.json`; the importer builds the found side with the same paths and the rules of
/// `scripts/mc-counts.ts`.
pub(crate) type CountsByPath = BTreeMap<String, u64>;

/// Reads `counts.json` into dotted paths. String leaves (the count time and the paths counted)
/// are not counts and are left out.
pub(crate) async fn read_baseline(path: &Path) -> Result<CountsByPath, ImportError> {
    let invalid = |reason: String| ImportError::Baseline {
        path: path.to_owned(),
        reason,
    };
    let text = crate::files::read_text(path).await?;
    let root: serde_json::Value =
        serde_json::from_str(&text).map_err(|error| invalid(error.to_string()))?;
    let mut counts = CountsByPath::new();
    flatten("", &root, &mut counts).map_err(invalid)?;
    Ok(counts)
}

fn flatten(
    prefix: &str,
    node: &serde_json::Value,
    counts: &mut CountsByPath,
) -> Result<(), String> {
    use serde_json::Value;
    match node {
        Value::Object(fields) => fields.iter().try_for_each(|(key, child)| {
            let path = if prefix.is_empty() {
                key.clone()
            } else {
                format!("{prefix}.{key}")
            };
            flatten(&path, child, counts)
        }),
        Value::Number(number) => {
            let count = number
                .as_u64()
                .ok_or_else(|| format!("{prefix} is not a whole count"))?;
            counts.insert(prefix.to_owned(), count);
            Ok(())
        }
        Value::String(_) => Ok(()),
        Value::Null | Value::Bool(_) | Value::Array(_) => {
            Err(format!("{prefix} is not a count, an object or a string"))
        }
    }
}
