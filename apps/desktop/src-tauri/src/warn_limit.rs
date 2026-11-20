//! Warn lines a web page can cause, at most one per error kind per minute. A page that loops on
//! a refused media request or a bad link would otherwise fill the daily log. The next line
//! written for a kind says how many were held back.
//!
//! The map holds one entry per kind, and kinds are `&'static str` literals, so it stays a few
//! entries long.
//!
//! Hand-written: no rate-limit crate is in the dependency tree, and this needs one clock read
//! and a map of a few entries.

use std::collections::BTreeMap;
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

const WINDOW: Duration = Duration::from_mins(1);

/// Where one error kind stands in its window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum KindWindow {
    Quiet,
    Holding { written_at: Instant, held: u64 },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Decision {
    Write { held: u64 },
    Hold,
}

fn step(window: KindWindow, now: Instant) -> (KindWindow, Decision) {
    match window {
        KindWindow::Quiet => (
            KindWindow::Holding {
                written_at: now,
                held: 0,
            },
            Decision::Write { held: 0 },
        ),
        KindWindow::Holding { written_at, held } => {
            if now.duration_since(written_at) >= WINDOW {
                (
                    KindWindow::Holding {
                        written_at: now,
                        held: 0,
                    },
                    Decision::Write { held },
                )
            } else {
                (
                    KindWindow::Holding {
                        written_at,
                        held: held.saturating_add(1),
                    },
                    Decision::Hold,
                )
            }
        }
    }
}

static WINDOWS: Mutex<BTreeMap<&'static str, KindWindow>> = Mutex::new(BTreeMap::new());

/// A warn line with `error.kind = kind`, unless one for the kind was written in the last minute.
pub fn warn(kind: &'static str, what: &str) {
    let decision = {
        let mut windows = WINDOWS.lock().unwrap_or_else(PoisonError::into_inner);
        let window = windows.entry(kind).or_insert(KindWindow::Quiet);
        let (next, decision) = step(*window, Instant::now());
        *window = next;
        decision
    };
    match decision {
        Decision::Write { held } => {
            tracing::warn!(error.kind = kind, log.held_count = held, "{what}");
        }
        Decision::Hold => {}
    }
}
