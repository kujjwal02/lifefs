//! The IO proc: Core Audio calls it on the IO thread with each buffer the tap delivers.

use std::sync::atomic::Ordering;

use cidre::{cat, core_audio as ca, os};

use super::TapCallback;

pub(super) extern "C" fn io_proc(
    _device: ca::Device,
    _now: &cat::AudioTimeStamp,
    input_data: &cat::AudioBufList<1>,
    input_time: &cat::AudioTimeStamp,
    _output_data: &mut cat::AudioBufList<1>,
    _output_time: &cat::AudioTimeStamp,
    callback: Option<&mut TapCallback>,
) -> os::Status {
    let Some(callback) = callback else {
        return os::Status::NO_ERR;
    };
    if input_data.number_buffers == 0 {
        return os::Status::NO_ERR;
    }
    let buffer = &input_data.buffers[0];
    #[expect(
        clippy::cast_ptr_alignment,
        reason = "the alignment is checked on the next line"
    )]
    let first_sample = buffer.data.cast::<f32>();
    if first_sample.is_null() || !first_sample.is_aligned() {
        return os::Status::NO_ERR;
    }
    let sample_count = buffer.data_bytes_size as usize / size_of::<f32>();
    // SAFETY: Core Audio owns the buffer for the length of this call. The pointer is non-null and
    // aligned, and the length comes from the buffer's own byte count. `check_format` confirmed
    // 32-bit float samples before the device started.
    let samples = unsafe { std::slice::from_raw_parts(first_sample, sample_count) };
    let has_host_time = input_time.flags.0 & cat::AudioTimeStampFlags::HOST_TIME_VALID.0 != 0;
    let host_time_ns = has_host_time.then(|| ca::host_time_to_nanos(input_time.host_time));
    let sample_rate_hz = callback.watch.sample_rate_hz.load(Ordering::Relaxed);
    callback
        .pusher
        .push_buffer(samples, host_time_ns, sample_rate_hz);
    os::Status::NO_ERR
}
