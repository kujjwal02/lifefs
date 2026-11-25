//! One look at the app for a control, and looking again until the wanted answer or the
//! deadline.

use std::ops::ControlFlow;
use std::time::{Duration, Instant};

use lifefs_accessibility::{AxFailure, Element};

use crate::selector::Selector;
use crate::walk::{Seen, WalkStop, walk};

const POLL_INTERVAL: Duration = Duration::from_millis(100);

/// Finds the elements a walk starts from, again on each look, so a window that opens during a
/// wait is seen.
pub type Roots<'app> = dyn Fn() -> Result<Vec<Element>, AxFailure> + 'app;

/// What one look found.
pub enum Look {
    Found(Seen),
    /// The walk read every element and none matched.
    Absent,
    /// The deadline cut the walk short before a match: neither found nor absent.
    Cut,
    /// The app did not answer.
    Unanswered(AxFailure),
}

/// The answer a command waits for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Want {
    Present,
    Gone,
    /// Present or gone, whichever the app shows.
    Either,
}

impl Want {
    fn holds(self, look: &Look) -> bool {
        match (self, look) {
            (Self::Present | Self::Either, Look::Found(_))
            | (Self::Gone | Self::Either, Look::Absent) => true,
            (Self::Gone, Look::Found(_))
            | (Self::Present, Look::Absent)
            | (Self::Present | Self::Gone | Self::Either, Look::Cut | Look::Unanswered(_)) => false,
        }
    }
}

/// The last look, and the count of elements it read.
pub struct Looked {
    pub look: Look,
    pub nodes_read: usize,
}

/// Looks again every 100 ms until the look is `want`, or the deadline passes.
pub fn look_until(
    roots: &Roots<'_>,
    selector: &Selector,
    max_nodes: usize,
    deadline: Instant,
    want: Want,
) -> Looked {
    loop {
        let looked = look(roots, selector, max_nodes, deadline);
        let now = Instant::now();
        if want.holds(&looked.look) || now >= deadline {
            return looked;
        }
        std::thread::sleep(POLL_INTERVAL.min(deadline - now));
    }
}

fn look(roots: &Roots<'_>, selector: &Selector, max_nodes: usize, deadline: Instant) -> Looked {
    let roots = match roots() {
        Ok(roots) => roots,
        Err(failure) => {
            return Looked {
                look: Look::Unanswered(failure),
                nodes_read: 0,
            };
        }
    };
    let end = walk(roots, max_nodes, deadline, |seen| {
        if seen.matches(selector) {
            ControlFlow::Break(seen.clone())
        } else {
            ControlFlow::Continue(())
        }
    });
    let look = match end.stop {
        WalkStop::Found(seen) => Look::Found(seen),
        WalkStop::Done => Look::Absent,
        WalkStop::OutOfTime => Look::Cut,
        WalkStop::AppBusy => Look::Unanswered(AxFailure::Busy),
    };
    Looked {
        look,
        nodes_read: end.nodes_read,
    }
}
