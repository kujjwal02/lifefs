//! The compression session with the capture's settings, and what it reports back about them.

use cidre::{arc, cf, cm, cv, vt};

use super::{EncoderError, EncoderPace, EncoderReadback, average_bit_rate_bps};
use crate::VideoCodec;
use crate::mac::stream::OutputSize;

/// A hardware session for `codec` at `size`, set up and prepared, with its readback.
pub(super) fn create(
    codec: VideoCodec,
    size: OutputSize,
    pace: EncoderPace,
) -> Result<(arc::R<vt::CompressionSession>, EncoderReadback), EncoderError> {
    let spec = cf::Dictionary::with_keys_values(
        &[vt::video_encoder_spec_keys::require_hw_accelerated_video_encoder()],
        &[cf::Boolean::value_true()],
    );
    let source_attributes = cf::Dictionary::with_keys_values(
        &[
            cv::pixel_buffer_keys::pixel_format(),
            cv::pixel_buffer_keys::width(),
            cv::pixel_buffer_keys::height(),
        ],
        &[
            &cf::Number::from_i32(i32::from_be_bytes(*b"420v")),
            &cf::Number::from_i64(i64::from(size.width_px)),
            &cf::Number::from_i64(i64::from(size.height_px)),
        ],
    );
    let codec_type = match codec {
        VideoCodec::Hevc => cm::VideoCodec::HEVC,
        VideoCodec::H264 => cm::VideoCodec::H264,
    };
    let created = vt::CompressionSession::new::<std::ffi::c_void>(
        size.width_px,
        size.height_px,
        codec_type,
        spec.as_deref(),
        source_attributes.as_deref(),
        None,
        None,
        std::ptr::null_mut(),
    );
    let mut session = created.map_err(|status| EncoderError::Create {
        codec,
        width: size.width_px,
        height: size.height_px,
        status: status.0.into(),
    })?;
    set_properties(&mut session, codec, size, pace)?;
    let readback = read_back(&session, codec);
    prepare(&mut session)?;
    Ok((session, readback))
}

fn set_properties(
    session: &mut vt::CompressionSession,
    codec: VideoCodec,
    size: OutputSize,
    pace: EncoderPace,
) -> Result<(), EncoderError> {
    set_frame_properties(session, codec, pace)?;
    set_rate_and_color_properties(session, average_bit_rate_bps(size))
}

/// The pace, the GOP shape and the profile.
fn set_frame_properties(
    session: &mut vt::CompressionSession,
    codec: VideoCodec,
    pace: EncoderPace,
) -> Result<(), EncoderError> {
    use vt::compression::properties::{keys, profile_level};
    let frames_per_second = crate::mac::FRAMES_PER_SECOND;
    let profile = match codec {
        VideoCodec::Hevc => profile_level::hevc::main_auto_lvl(),
        VideoCodec::H264 => profile_level::h264::high_auto_lvl(),
    };
    let properties: [(&'static str, &cf::String, &cf::Type); 7] = [
        (
            "RealTime",
            keys::real_time(),
            match pace {
                EncoderPace::RealTime => cf::Boolean::value_true(),
                EncoderPace::Offline => cf::Boolean::value_false(),
            },
        ),
        (
            "AllowFrameReordering",
            keys::allow_frame_reordering(),
            cf::Boolean::value_false(),
        ),
        (
            "AllowOpenGOP",
            keys::allow_open_gop(),
            cf::Boolean::value_false(),
        ),
        ("ProfileLevel", keys::profile_lvl(), profile),
        (
            "MaxKeyFrameInterval",
            keys::max_key_frame_interval(),
            &cf::Number::from_i32(frames_per_second * 2),
        ),
        (
            "MaxKeyFrameIntervalDuration",
            keys::max_key_frame_interval_duration(),
            &cf::Number::from_f64(2.0),
        ),
        (
            "ExpectedFrameRate",
            keys::expected_frame_rate(),
            &cf::Number::from_i32(frames_per_second),
        ),
    ];
    set_each(session, properties)
}

/// The bit rate with its burst cap, and BT.709.
fn set_rate_and_color_properties(
    session: &mut vt::CompressionSession,
    bit_rate_bps: i32,
) -> Result<(), EncoderError> {
    use vt::compression::properties::keys;
    let burst_bytes = cf::Number::from_i64(i64::from(bit_rate_bps) * 2 / 8);
    let burst_window_s = cf::Number::from_f64(1.0);
    let data_rate_limits =
        cf::Array::from_type_refs(&[burst_bytes.as_type_ref(), burst_window_s.as_type_ref()])
            .ok_or(EncoderError::Property {
                property: "DataRateLimits",
                status: -1,
            })?;
    let properties: [(&'static str, &cf::String, &cf::Type); 5] = [
        (
            "AverageBitRate",
            keys::avarage_bit_rate(),
            &cf::Number::from_i32(bit_rate_bps),
        ),
        (
            "DataRateLimits",
            keys::data_rate_limits(),
            &data_rate_limits,
        ),
        (
            "ColorPrimaries",
            keys::color_primaries(),
            cv::image_buf_attach::color_primaries::itu_r_709_2(),
        ),
        (
            "TransferFunction",
            keys::transfer_fn(),
            cv::image_buf_attach::transfer_fn::itu_r_709_2(),
        ),
        (
            "YCbCrMatrix",
            keys::ycbcr_matrix(),
            cv::image_buf_attach::ycbcr_matrix::itu_r_709_2(),
        ),
    ];
    set_each(session, properties)
}

fn set_each<const N: usize>(
    session: &mut vt::CompressionSession,
    properties: [(&'static str, &cf::String, &cf::Type); N],
) -> Result<(), EncoderError> {
    for (property, key, value) in properties {
        session
            .set_prop(key, Some(value))
            .map_err(|status| EncoderError::Property {
                property,
                status: status.0.into(),
            })?;
    }
    Ok(())
}

fn prepare(session: &mut vt::CompressionSession) -> Result<(), EncoderError> {
    session.prepare().map_err(|status| EncoderError::Property {
        property: "PrepareToEncodeFrames",
        status: status.0.into(),
    })
}

fn read_back(session: &vt::CompressionSession, codec: VideoCodec) -> EncoderReadback {
    use vt::compression::properties::keys;
    let read_bool = |key: &cf::String| {
        session
            .prop(key)
            .ok()
            .flatten()
            .and_then(|value| value.try_as_boolean().map(cf::Boolean::value))
    };
    // VideoToolbox has the key, but cidre binds no accessor for it.
    let hardware_key = cf::String::from_str("UsingHardwareAcceleratedVideoEncoder");
    EncoderReadback {
        codec,
        is_hardware: read_bool(&hardware_key),
        is_open_gop_allowed: read_bool(keys::allow_open_gop()),
        encoder_id: session
            .prop(keys::encoder_id())
            .ok()
            .flatten()
            .and_then(|value| value.try_as_string().map(ToString::to_string)),
    }
}
