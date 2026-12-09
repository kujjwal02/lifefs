//! The size caps: a call's dump folder holds 50 MB, and the day's metrics file 50 MB. Past its cap
//! a target takes no more rows, and the cap is logged once.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError, Weak};
use std::time::{Duration, Instant};

use jiff::civil::Date;

use crate::private_file::redacted_path;

/// What one call's dump folder may hold before its metrics stop.
pub const DUMP_FOLDER_MAX_BYTES: u64 = 50 * 1024 * 1024;
/// What one day's metrics file may hold before its rows stop until the next UTC day.
pub const DAILY_FILE_MAX_BYTES: u64 = 50 * 1024 * 1024;
/// Other writers grow the folder too, so its size is read again this often.
const FOLDER_MEASURE_INTERVAL: Duration = Duration::from_secs(30);

/// The budget of each dump folder some scope writes, so two scopes on one folder count each
/// other's rows and warn once.
static FOLDER_BUDGETS: Mutex<Vec<(PathBuf, Weak<Mutex<FolderBudget>>)>> = Mutex::new(Vec::new());

/// Whether a target still takes rows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Room {
    #[default]
    Open,
    /// The cap was reached and logged.
    Full,
}

#[derive(Default)]
pub(super) struct FolderBudget {
    measured_bytes: u64,
    measured_at: Option<Instant>,
    written_bytes: u64,
    room: Room,
}

/// The budget the scopes on `folder` share, made by the first.
pub(super) fn folder_budget(folder: &Path) -> Arc<Mutex<FolderBudget>> {
    let mut budgets = FOLDER_BUDGETS
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    budgets.retain(|(_, budget)| budget.strong_count() > 0);
    if let Some(budget) = budgets
        .iter()
        .filter(|(budget_folder, _)| budget_folder == folder)
        .find_map(|(_, budget)| budget.upgrade())
    {
        return budget;
    }
    let budget = Arc::new(Mutex::new(FolderBudget::default()));
    budgets.push((folder.to_path_buf(), Arc::downgrade(&budget)));
    budget
}

/// Whether `folder` has room for `line_bytes` more, which it then counts.
pub(super) fn folder_has_room(
    budget: &Mutex<FolderBudget>,
    folder: &Path,
    line_bytes: u64,
) -> bool {
    let mut budget = budget.lock().unwrap_or_else(PoisonError::into_inner);
    if budget.room == Room::Full {
        return false;
    }
    let now = Instant::now();
    if budget
        .measured_at
        .is_none_or(|at| now.duration_since(at) >= FOLDER_MEASURE_INTERVAL)
    {
        budget.measured_bytes = folder_size_bytes(folder);
        budget.measured_at = Some(now);
        budget.written_bytes = 0;
    }
    let total_bytes = budget
        .measured_bytes
        .saturating_add(budget.written_bytes)
        .saturating_add(line_bytes);
    if total_bytes > DUMP_FOLDER_MAX_BYTES {
        budget.room = Room::Full;
        tracing::warn!(
            file.directory = %redacted_path(folder),
            file.size = DUMP_FOLDER_MAX_BYTES,
            "the call's dump folder reached its size cap; its metrics stop"
        );
        return false;
    }
    budget.written_bytes += line_bytes;
    true
}

/// The day's metrics file: its UTC date, the bytes it holds, and whether its cap was reached.
#[derive(Default)]
pub(super) struct DayBudget {
    day: Option<Date>,
    bytes: u64,
    room: Room,
}

/// Whether the day file at `path` has room for `line_bytes` more, which it then counts. A new
/// UTC day starts from the file's size on disk, since another process may append to it too.
pub(super) fn day_has_room(
    budget: &Mutex<DayBudget>,
    path: &Path,
    day: Date,
    line_bytes: u64,
) -> bool {
    let mut budget = budget.lock().unwrap_or_else(PoisonError::into_inner);
    if budget.day != Some(day) {
        *budget = DayBudget {
            day: Some(day),
            bytes: std::fs::metadata(path).map_or(0, |metadata| metadata.len()),
            room: Room::Open,
        };
    }
    if budget.room == Room::Full {
        return false;
    }
    if budget.bytes.saturating_add(line_bytes) > DAILY_FILE_MAX_BYTES {
        budget.room = Room::Full;
        tracing::warn!(
            file.path = %redacted_path(path),
            file.size = DAILY_FILE_MAX_BYTES,
            "the day's metrics file reached its size cap; its rows stop until the next UTC day"
        );
        return false;
    }
    budget.bytes += line_bytes;
    true
}

/// The bytes the files under `folder` hold. A folder that cannot be read counts as empty.
#[must_use]
pub fn folder_size_bytes(folder: &Path) -> u64 {
    let Ok(entries) = std::fs::read_dir(folder) else {
        return 0;
    };
    entries
        .filter_map(Result::ok)
        .map(|entry| match entry.file_type() {
            Ok(file_type) if file_type.is_dir() => folder_size_bytes(&entry.path()),
            Ok(_) => entry.metadata().map_or(0, |metadata| metadata.len()),
            Err(_) => 0,
        })
        .fold(0, u64::saturating_add)
}
