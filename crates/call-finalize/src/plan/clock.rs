//! Clock readings, and the runs of segments that one reading places together.

use std::collections::BTreeMap;

use stem_writer::{AudioManifest, SegmentState};
use video_capture::ClockRecord;

/// Readings whose UTC minus host time agree this closely come from one boot with no sleep
/// between, so one of them places them all. A sleep stops host time for at least seconds, and
/// a reboot restarts it.
const SAME_CLOCK_RUN_NS: i128 = 500_000_000;

/// A clock reading as nanoseconds: host time and UTC at one instant.
#[derive(Debug, Clone, Copy)]
pub(super) struct ClockReading {
    host_time_ns: u64,
    utc_ns: i128,
}

impl ClockReading {
    pub(super) fn utc_ns_at(self, host_time_ns: u64) -> i128 {
        self.utc_ns + i128::from(host_time_ns) - i128::from(self.host_time_ns)
    }

    fn utc_minus_host_ns(self) -> i128 {
        self.utc_ns - i128::from(self.host_time_ns)
    }
}

/// The first reading of each run of segments recorded within one boot with no sleep between.
/// Each reading has its own error and the clocks drift apart slowly, so placing a run's
/// segments by one reading keeps their host time spacing exact.
#[derive(Default)]
pub(super) struct ClockRuns {
    firsts: Vec<ClockReading>,
}

impl ClockRuns {
    pub(super) fn run_reading(&mut self, reading: ClockReading) -> ClockReading {
        let offset_ns = reading.utc_minus_host_ns();
        if let Some(first) = self
            .firsts
            .iter()
            .find(|first| (first.utc_minus_host_ns() - offset_ns).abs() <= SAME_CLOCK_RUN_NS)
        {
            return *first;
        }
        self.firsts.push(reading);
        reading
    }
}

impl From<ClockRecord> for ClockReading {
    fn from(clock: ClockRecord) -> Self {
        Self {
            host_time_ns: clock.host_time_ns,
            utc_ns: clock.utc.as_nanosecond(),
        }
    }
}

impl From<stem_writer::ClockRecord> for ClockReading {
    fn from(clock: stem_writer::ClockRecord) -> Self {
        Self {
            host_time_ns: clock.host_time_ns,
            utc_ns: clock.utc.as_nanosecond(),
        }
    }
}

/// Each closed or recovered audio segment's clock reading, as its run places it.
pub(super) fn audio_clocks(
    audio: &AudioManifest,
    clock_runs: &mut ClockRuns,
) -> BTreeMap<u32, ClockReading> {
    let mut audio_segments: Vec<_> = audio
        .segments
        .iter()
        .filter(|segment| {
            matches!(
                segment.state,
                SegmentState::Closed | SegmentState::Recovered
            )
        })
        .collect();
    audio_segments.sort_by_key(|segment| segment.number);
    audio_segments
        .into_iter()
        .filter_map(|segment| {
            let reading = clock_runs.run_reading(ClockReading::from(segment.clock?));
            Some((segment.number, reading))
        })
        .collect()
}
