//! Run database names: `lifefs_run_<worktree key>_<unix s>_<n>_<pid>`. The second lets a sweep
//! drop abandoned runs by age, the pid lets it skip runs whose process lives, and `n` counts the
//! databases this process made, so two steps that start in the same second never share a name.

use std::sync::atomic::{AtomicU32, Ordering};

use jiff::Timestamp;

pub const RUN_PREFIX: &str = "lifefs_run_";

static MADE: AtomicU32 = AtomicU32::new(0);

/// A name no other run database of this machine has.
pub fn fresh(worktree: &str) -> String {
    format!(
        "{RUN_PREFIX}{worktree}_{}_{}_{}",
        Timestamp::now().as_second(),
        MADE.fetch_add(1, Ordering::Relaxed),
        std::process::id()
    )
}

/// When a run database of `worktree` was made, in unix seconds.
pub fn created_s(name: &str, worktree: &str) -> Option<i64> {
    name.strip_prefix(RUN_PREFIX)?
        .strip_prefix(worktree)?
        .strip_prefix('_')?
        .split('_')
        .next()?
        .parse()
        .ok()
}

/// The worktree key of a run database. The key has underscores, so it is cut from the right.
pub fn key_of(name: &str) -> Option<&str> {
    name.strip_prefix(RUN_PREFIX)?.rsplitn(4, '_').nth(3)
}

/// Whether the process that made run database `name` still runs on this machine. The Postgres
/// container and every kit run share one machine, so the pid means the same process to both. A
/// process owned by another user answers "not permitted", which also means it lives.
pub fn is_of_live_process(name: &str) -> bool {
    let Some(pid) = name
        .strip_prefix(RUN_PREFIX)
        .and_then(|rest| rest.rsplit('_').next())
        .and_then(|pid| pid.parse::<i32>().ok())
        .and_then(rustix::process::Pid::from_raw)
    else {
        return false;
    };
    !matches!(
        rustix::process::test_kill_process(pid),
        Err(rustix::io::Errno::SRCH)
    )
}
