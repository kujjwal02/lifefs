//! When a segment moves a stem to another device. The HAL listeners only flag changes; this
//! module decides, from those flags and what the stems delivered, whether to swap the mic or
//! rebuild the tap. It reads the HAL only after a change, never on a timer.
//!
//! - Changes settle first: 1 s, or 1.5 s when Bluetooth joined or left the route. Rebuilds
//!   during Bluetooth churn fail.
//! - The mic moves when the rule picks another input, or when its device went away. The new
//!   stream opens beside the old one. It takes over on its first non-zero buffer, or after 2 s
//!   of zeros counted from its first buffer. A stream with no buffer within 5 s is dropped.
//! - A mid-call pick under `AvoidBluetooth` never returns a Bluetooth, virtual or
//!   unknown-transport input. With no safe input left, a changed pick keeps the old stream and
//!   a lost mic leaves the stem with no mic until one appears.
//! - The tap is rebuilt only on evidence: its aggregate died, its format changed rate, its
//!   buffers arrive at another rate than their stamps say, it went stale after an output route
//!   change, or it delivered nothing for 5 s. Silence is never evidence. At most 4 rebuilds per
//!   episode, 15 s apart; an episode ends after 60 s without one.

mod delivered_rate;
mod mic_candidate;

use std::time::{Duration, Instant};

use capture::{
    BluetoothRoute, CaptureError, HalChanges, MicMoment, MicRequest, MicRule, MicStream, TapHealth,
};
use capture_protocol::DeviceChangeCause;

pub(crate) use delivered_rate::DeliveredRate;
pub(crate) use mic_candidate::{CandidateState, MicCandidate, Takeover, buffer_end_ns};

/// Quiet time after a device change before acting on it.
const SETTLE: Duration = Duration::from_secs(1);
/// Quiet time after a change that moved Bluetooth in or out of the route.
const BLUETOOTH_SETTLE: Duration = Duration::from_millis(1_500);
/// A tap with no buffer for this long after a route change is stale. It delivers every 10 ms
/// or so when healthy, silence included.
const STALE_LIMIT: Duration = Duration::from_secs(1);
/// How long after a default-output change a stale tap still counts as caused by it.
const ROUTE_WATCH: Duration = Duration::from_secs(10);
/// A tap with no buffer for this long is stalled, route change or not.
const STALL_LIMIT: Duration = Duration::from_secs(5);
const REBUILD_COOLDOWN: Duration = Duration::from_secs(15);
const REBUILDS_PER_EPISODE: u32 = 4;
/// An episode ends once this long passes without a rebuild.
const EPISODE_QUIET: Duration = Duration::from_secs(60);
/// A mic that would not open is tried again after this long, if nothing changes first.
const MIC_RETRY: Duration = Duration::from_secs(15);

/// What the rebuild limits allow now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RebuildDecision {
    Allowed,
    CoolingDown,
    Exhausted,
}

/// What to do with the mic after a device change.
pub(crate) enum MicSwap {
    /// Open a new stream for this cause, with this request.
    Open(DeviceChangeCause, MicRequest),
    /// The mic is lost and no safe input is left: record no mic until one appears.
    Unavailable(DeviceChangeCause, CaptureError),
}

/// The device rules' state for one segment.
pub(crate) struct DeviceWatch {
    rule: MicRule,
    route: BluetoothRoute,
    settle_until: Option<Instant>,
    is_mic_check_due: bool,
    mic_retry_at: Option<Instant>,
    output_changed_at: Option<Instant>,
    /// The built-in mic's UID while the lid is closed and the mic delivered only zeros.
    lid_muted_uid: Option<String>,
    /// Evidence that already led to a rebuild whose open failed, so the tap stays closed until
    /// the next try.
    unfinished_rebuild: Option<DeviceChangeCause>,
    rebuild_count: u32,
    last_rebuild_at: Option<Instant>,
}

impl DeviceWatch {
    /// `lid_muted_uid` carries the skipped built-in mic over from the call's last segment.
    pub(crate) fn new(rule: MicRule, lid_muted_uid: Option<String>) -> Self {
        Self {
            rule,
            route: capture::bluetooth_route(),
            settle_until: None,
            is_mic_check_due: false,
            mic_retry_at: None,
            output_changed_at: None,
            lid_muted_uid,
            unfinished_rebuild: None,
            rebuild_count: 0,
            last_rebuild_at: None,
        }
    }

    /// Takes the listeners' flags and restarts the settle time when any are set.
    pub(crate) fn take_changes(&mut self, now: Instant) -> HalChanges {
        let changes = capture::take_hal_changes();
        if !changes.any() {
            return changes;
        }
        let route = capture::bluetooth_route();
        let is_bluetooth_change = route != self.route;
        self.route = route;
        let settle = if is_bluetooth_change {
            BLUETOOTH_SETTLE
        } else {
            SETTLE
        };
        // A short settle after a Bluetooth one must not end the Bluetooth wait early.
        let until = now + settle;
        self.settle_until = Some(
            self.settle_until
                .map_or(until, |existing| existing.max(until)),
        );
        if changes.default_input || changes.device_list {
            self.is_mic_check_due = true;
            self.mic_retry_at = None;
        }
        // A device-list change alone is no route change: the tap's own aggregate fires one
        // whenever it opens or closes.
        if changes.default_output {
            self.output_changed_at = Some(now);
        }
        tracing::info!(
            hal.default_input_changed = changes.default_input,
            hal.default_output_changed = changes.default_output,
            hal.device_list_changed = changes.device_list,
            bluetooth.default_input = route.default_input_is_bluetooth,
            bluetooth.default_output = route.default_output_is_bluetooth,
            bluetooth.devices = route.bluetooth_devices,
            device.settle_ms = u64::try_from(settle.as_millis()).unwrap_or(0),
            "device.changes"
        );
        changes
    }

    fn is_settled(&self, now: Instant) -> bool {
        self.settle_until.is_none_or(|until| now >= until)
    }

    /// The built-in mic went quiet with the lid closed: pick without it until the lid opens.
    pub(crate) fn skip_lid_muted_mic(&mut self, uid: Option<String>) {
        self.lid_muted_uid = uid;
    }

    /// The built-in mic skipped since the lid closed, for the call's next segment.
    pub(crate) fn lid_muted_uid(&self) -> Option<String> {
        self.lid_muted_uid.clone()
    }

    /// The pick request at `moment`. Reads the lid state only while the built-in mic is
    /// skipped.
    pub(crate) fn mic_request(&mut self, moment: MicMoment) -> MicRequest {
        if self.lid_muted_uid.is_some() && is_lid_closed() == Some(false) {
            tracing::info!("mic.lid_opened");
            self.lid_muted_uid = None;
        }
        MicRequest {
            rule: self.rule,
            moment,
            skipped_uid: self.lid_muted_uid.clone(),
        }
    }

    /// What to do with the mic now, if anything. `lost_cause` is set while the mic is lost or
    /// absent, and `mic` is `None` while absent. Reads the HAL only when a change or a retry
    /// is due.
    pub(crate) fn mic_swap(
        &mut self,
        now: Instant,
        mic: Option<&MicStream>,
        lost_cause: Option<DeviceChangeCause>,
    ) -> Option<MicSwap> {
        if !self.is_settled(now) || self.mic_retry_at.is_some_and(|retry_at| now < retry_at) {
            return None;
        }
        let (Some(mic), None) = (mic, lost_cause) else {
            return Some(self.lost_mic_swap(now, lost_cause));
        };
        if !std::mem::take(&mut self.is_mic_check_due) {
            return None;
        }
        self.repicked_mic_swap(mic)
    }

    /// The swap for a lost or absent mic: open the picked input, or report that none is safe.
    fn lost_mic_swap(&mut self, now: Instant, lost_cause: Option<DeviceChangeCause>) -> MicSwap {
        let cause = lost_cause.unwrap_or(DeviceChangeCause::MicLost);
        self.is_mic_check_due = false;
        let request = self.mic_request(MicMoment::MidCall);
        match capture::mic_pick(&request) {
            Ok(_) => MicSwap::Open(cause, request),
            Err(error) => {
                self.mic_open_failed(now);
                MicSwap::Unavailable(cause, error)
            }
        }
    }

    /// Picks again for a recording mic. A swap is due only when the pick names another device.
    fn repicked_mic_swap(&mut self, mic: &MicStream) -> Option<MicSwap> {
        let request = self.mic_request(MicMoment::MidCall);
        let pick = match capture::mic_pick(&request) {
            Ok(pick) => pick,
            Err(error) => {
                // No safe input: the old stream records on.
                log_mic_pick_failed(&error);
                return None;
            }
        };
        let current = mic.pick();
        tracing::info!(
            mic.transport = %pick.transport,
            mic.rule = %pick.rule,
            mic.reason = %pick.reason,
            mic.default_input_transport = %pick.default_input_transport,
            "mic.repicked"
        );
        (pick.device_uid != current.device_uid)
            .then_some(MicSwap::Open(DeviceChangeCause::MicPickChanged, request))
    }

    /// A new mic stream did not open. Try again after `MIC_RETRY` or at the next change.
    pub(crate) fn mic_open_failed(&mut self, now: Instant) {
        self.mic_retry_at = Some(now + MIC_RETRY);
    }

    /// Why to rebuild the tap now, if at all. `health` is `None` while the tap is closed after a
    /// failed rebuild. `last_delivery` is the later of the tap's last buffer and its open.
    pub(crate) fn tap_rebuild_cause(
        &mut self,
        now: Instant,
        health: Option<TapHealth>,
        last_delivery: Option<Instant>,
        is_rate_mismatched: bool,
    ) -> Option<DeviceChangeCause> {
        if self
            .output_changed_at
            .is_some_and(|changed_at| now.duration_since(changed_at) > ROUTE_WATCH)
        {
            self.output_changed_at = None;
        }
        if !self.is_settled(now) {
            return None;
        }
        let Some(health) = health else {
            return self.unfinished_rebuild;
        };
        if health.is_aggregate_dead {
            return Some(DeviceChangeCause::TapAggregateDied);
        }
        if health.format_changes > 0 {
            return Some(DeviceChangeCause::TapFormatChanged);
        }
        if is_rate_mismatched {
            return Some(DeviceChangeCause::TapRateMismatch);
        }
        let quiet = last_delivery.map(|at| now.duration_since(at));
        if quiet.is_some_and(|quiet| quiet >= STALL_LIMIT) {
            return Some(DeviceChangeCause::TapStalled);
        }
        let is_stale = quiet.is_none_or(|quiet| quiet >= STALE_LIMIT);
        (self.output_changed_at.is_some() && is_stale)
            .then_some(DeviceChangeCause::TapStaleAfterRouteChange)
    }

    /// Counts a rebuild when the limits allow one.
    pub(crate) fn take_rebuild(&mut self, now: Instant) -> RebuildDecision {
        if let Some(last) = self.last_rebuild_at {
            let since = now.duration_since(last);
            if since < REBUILD_COOLDOWN {
                return RebuildDecision::CoolingDown;
            }
            if since >= EPISODE_QUIET {
                self.rebuild_count = 0;
            }
        }
        if self.rebuild_count >= REBUILDS_PER_EPISODE {
            return RebuildDecision::Exhausted;
        }
        self.rebuild_count += 1;
        self.last_rebuild_at = Some(now);
        RebuildDecision::Allowed
    }

    pub(crate) fn rebuild_count(&self) -> u32 {
        self.rebuild_count
    }

    /// The tap reopened: its evidence starts over.
    pub(crate) fn tap_rebuilt(&mut self) {
        self.output_changed_at = None;
        self.unfinished_rebuild = None;
    }

    /// The rebuild's open failed: the tap stays closed and the next try waits for the cooldown.
    pub(crate) fn tap_open_failed(&mut self, cause: DeviceChangeCause) {
        self.unfinished_rebuild = Some(cause);
        self.output_changed_at = None;
    }
}

/// Whether a reader's buffers reach their stem, or a new mic stream's reach its takeover.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Delivery {
    Recorded,
    /// Thrown away, as a stream that opens silent delivers nothing.
    #[cfg_attr(
        not(debug_assertions),
        expect(
            dead_code,
            reason = "only a debug build's injected event discards a reader"
        )
    )]
    Discarded,
}

impl Delivery {
    /// What a tap that opens now delivers. Debug builds can inject a silent one.
    pub(crate) fn of_new_tap() -> Self {
        #[cfg(debug_assertions)]
        if crate::inject::take_next_tap() == crate::inject::NextStream::Silenced {
            return Self::Discarded;
        }
        Self::Recorded
    }

    /// What a new mic stream beside the recording one delivers. Debug builds can inject one
    /// with no buffers.
    pub(crate) fn of_new_candidate() -> Self {
        #[cfg(debug_assertions)]
        if crate::inject::take_next_candidate() == crate::inject::NextStream::Silenced {
            return Self::Discarded;
        }
        Self::Recorded
    }
}

/// Whether the lid is closed. Debug builds can inject the state.
pub(crate) fn is_lid_closed() -> Option<bool> {
    #[cfg(debug_assertions)]
    if let Some(is_closed) = crate::inject::lid_closed() {
        return Some(is_closed);
    }
    capture::is_lid_closed()
}

fn log_mic_pick_failed(error: &dyn std::fmt::Display) {
    tracing::warn!(exception.message = %error, "mic.pick_failed");
}
