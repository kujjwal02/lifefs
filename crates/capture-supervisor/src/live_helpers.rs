//! The helper processes that run now, across every call, for the app's host sampler. The sampler
//! reads only these pids, so it never walks the Mac's whole process table to find them.

use std::sync::{Mutex, MutexGuard, PoisonError};

use crate::helper_slot::HelperRole;

static LIVE_HELPERS: Mutex<Vec<LiveHelper>> = Mutex::new(Vec::new());

/// One running helper process.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LiveHelper {
    pub pid: u32,
    pub role: HelperRole,
}

/// Keeps a helper in the list while its `Helper` lives. A killed helper stays listed until the
/// call thread drops it; the sampler finds no process for its pid and leaves it out.
pub(crate) struct ListedHelper(LiveHelper);

impl ListedHelper {
    pub(crate) fn list(pid: u32, role: HelperRole) -> Self {
        let helper = LiveHelper { pid, role };
        lock_live_helpers().push(helper);
        Self(helper)
    }
}

impl Drop for ListedHelper {
    fn drop(&mut self) {
        let listed = self.0;
        lock_live_helpers().retain(|helper| *helper != listed);
    }
}

/// The helper processes that run now.
#[must_use]
pub fn live_helpers() -> Vec<LiveHelper> {
    lock_live_helpers().clone()
}

fn lock_live_helpers() -> MutexGuard<'static, Vec<LiveHelper>> {
    LIVE_HELPERS.lock().unwrap_or_else(PoisonError::into_inner)
}
