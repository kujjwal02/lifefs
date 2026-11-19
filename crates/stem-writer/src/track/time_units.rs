//! Conversions between sample counts, nanoseconds and milliseconds.

use crate::OUTPUT_RATE_HZ;

pub(super) const NS_PER_S: u128 = 1_000_000_000;

pub(super) fn ns_for_samples(samples: u64, rate_hz: u32) -> u128 {
    u128::from(samples) * NS_PER_S / u128::from(rate_hz.max(1))
}

pub(super) fn samples_for_ns(length_ns: u128, rate_hz: u32) -> u64 {
    let samples = (length_ns * u128::from(rate_hz) + NS_PER_S / 2) / NS_PER_S;
    u64::try_from(samples).unwrap_or(u64::MAX)
}

pub(super) fn output_samples_for(length_ns: u128) -> u64 {
    samples_for_ns(length_ns, OUTPUT_RATE_HZ)
}

#[expect(
    clippy::cast_precision_loss,
    reason = "sample counts stay far below 2^52"
)]
pub(super) fn ms_for_output(samples: u64) -> f64 {
    samples as f64 * 1e3 / f64::from(OUTPUT_RATE_HZ)
}

pub(super) fn whole_ns(nanos: u128) -> u64 {
    u64::try_from(nanos).unwrap_or(u64::MAX)
}

pub(super) fn signed_ns(nanos: u128) -> i128 {
    i128::try_from(nanos).unwrap_or(i128::MAX)
}

#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "a non-negative span far below 2^64 ns"
)]
pub(super) fn u128_from_f64(nanos: f64) -> u128 {
    nanos.round().max(0.0) as u128
}

#[expect(
    clippy::cast_precision_loss,
    reason = "spans within a call stay far below 2^52 ns"
)]
pub(super) fn ms_from_ns(nanos: i128) -> f64 {
    nanos as f64 / 1e6
}
