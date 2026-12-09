//! What the app's host sampler needs from the supervisor: the helper processes that run now, and
//! the metric scopes of the calls that record, which take each host sample. The supervisor owns
//! one book and hands the app a `HostGauges` handle, so the sampler reads only these pids and
//! never walks the Mac's whole process table.
//!
//! Each entry lives exactly as long as the guard its owner holds: a `Helper` holds its
//! `ListedHelper`, a call thread holds its `ListedCall`. The book is therefore bounded by the
//! supervisor's own calls, at most one audio and one video helper each.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use telemetry::metrics::{GaugeSample, GaugeSet, MetricsScope};

use crate::helper_slot::HelperRole;

/// One running helper process.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LiveHelper {
    pub pid: u32,
    pub role: HelperRole,
}

/// The supervisor's book of live helpers and recording calls. Cloning shares the book. A book
/// made with `default` and never given to a supervisor stays empty: no helper and no call.
#[derive(Clone, Default)]
pub struct HostGauges {
    book: Arc<Mutex<GaugeBook>>,
}

#[derive(Default)]
struct GaugeBook {
    /// Tells entries apart: two helpers can share a pid once the first has exited.
    next_entry: u64,
    helpers: Vec<(u64, LiveHelper)>,
    recording_calls: Vec<RecordingCall>,
}

struct RecordingCall {
    entry: u64,
    scope: Arc<MetricsScope>,
    gauges: GaugeSet,
}

impl HostGauges {
    /// The helper processes that run now.
    #[must_use]
    pub fn live_helpers(&self) -> Vec<LiveHelper> {
        self.lock()
            .helpers
            .iter()
            .map(|(_, helper)| *helper)
            .collect()
    }

    /// Sets the app's host gauges in every recording call's rows.
    pub fn set_host_samples(&self, samples: &[GaugeSample]) {
        for call in &mut self.lock().recording_calls {
            call.gauges.set_all(&call.scope, samples);
        }
    }

    pub(crate) fn list_helper(&self, pid: u32, role: HelperRole) -> ListedHelper {
        let mut book = self.lock();
        let entry = book.take_entry();
        book.helpers.push((entry, LiveHelper { pid, role }));
        ListedHelper {
            book: self.clone(),
            entry,
        }
    }

    pub(crate) fn list_call(&self, scope: Arc<MetricsScope>) -> ListedCall {
        let mut book = self.lock();
        let entry = book.take_entry();
        book.recording_calls.push(RecordingCall {
            entry,
            scope,
            gauges: GaugeSet::default(),
        });
        ListedCall {
            book: self.clone(),
            entry,
        }
    }

    fn lock(&self) -> MutexGuard<'_, GaugeBook> {
        self.book.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl crate::Supervisor {
    /// The book of live helpers and recording calls the app's host sampler reads.
    #[must_use]
    pub fn host_gauges(&self) -> HostGauges {
        self.shared.host_gauges.clone()
    }
}

impl GaugeBook {
    const fn take_entry(&mut self) -> u64 {
        let entry = self.next_entry;
        self.next_entry = self.next_entry.wrapping_add(1);
        entry
    }
}

/// Keeps a helper in the book while its `Helper` lives. A killed helper stays listed until the
/// call thread drops it; the sampler finds no process for its pid and leaves it out.
pub(crate) struct ListedHelper {
    book: HostGauges,
    entry: u64,
}

impl Drop for ListedHelper {
    fn drop(&mut self) {
        let entry = self.entry;
        self.book
            .lock()
            .helpers
            .retain(|(listed, _)| *listed != entry);
    }
}

/// Keeps a call's scope in the book while the call records.
pub(crate) struct ListedCall {
    book: HostGauges,
    entry: u64,
}

impl Drop for ListedCall {
    fn drop(&mut self) {
        let entry = self.entry;
        self.book
            .lock()
            .recording_calls
            .retain(|call| call.entry != entry);
    }
}
