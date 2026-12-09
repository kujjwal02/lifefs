//! Reads a parsed telemetry line into a [`DetectorLine`]. A field a line may leave out reads
//! as absent. A field with the wrong type or an unknown code refuses the line, with an error
//! that names the field and the valid options.

use jiff::{SignedDuration, Timestamp};
use telemetry::parsed::{Entry, Line};

use super::fields::Fields;
use super::{
    AudioSignal, CallMoment, CallRef, CallSignal, CaptionArrival, CaptionReport, DetectorLine,
    GlobalSignal, LineBody, LineError, MeetSignal, PagePresence, PortHold, Restarts, VideoSignal,
};
use crate::captions::CaptionFrames;
use crate::context::{CallPlatform, ExtensionLink};
use crate::ids::{CallLogId, TraceKey};
use crate::line_names as names;
use capture_protocol::{AudioOutageEnd, VideoErrorKind, VideoGapCause};
use lifefs_core::SourceKind;

/// The detector line in `line`. `Ok(None)`: the detectors do not read this line.
pub(crate) fn read(line: &Line) -> Result<Option<DetectorLine>, LineError> {
    let log = match &line.entry {
        Entry::Log(log) => log,
        Entry::Resource(_)
        | Entry::Dump { .. }
        | Entry::Span(_)
        | Entry::Metric(_)
        | Entry::Env(_) => return Ok(None),
    };
    let Some(name) = log.event_name().and_then(known_name) else {
        return Ok(None);
    };
    let fields = Fields {
        line: name,
        attributes: &log.attributes,
    };
    let body = if let Some(global) = global_signal(&fields)? {
        LineBody::Global(global)
    } else {
        let Some(signal) = call_signal(&fields, line.at)? else {
            return Ok(None);
        };
        match line.trace_id() {
            Some(trace) => LineBody::Call {
                about: call_ref(&fields, trace, &signal)?,
                signal,
            },
            None => LineBody::Untraced,
        }
    };
    Ok(Some(DetectorLine {
        at: line.at,
        name,
        body,
    }))
}

fn known_name(name: &str) -> Option<&'static str> {
    names::EMITTED
        .into_iter()
        .chain(names::AWAITED)
        .find(|known| *known == name)
}

fn call_ref(fields: &Fields<'_>, trace: &str, signal: &CallSignal) -> Result<CallRef, LineError> {
    let named = fields
        .text(names::SOURCE_KIND)?
        .map(|code| {
            code.parse::<SourceKind>()
                .map_err(|refusal| LineError::UnknownCode {
                    line: fields.line,
                    field: names::SOURCE_KIND,
                    found: refusal.found,
                    options: refusal.expected.join(", "),
                })
        })
        .transpose()?
        .and_then(CallPlatform::of_source_kind);
    let implied = match signal {
        CallSignal::Meet(_) => Some(CallPlatform::Meet),
        CallSignal::Huddle(_) => Some(CallPlatform::SlackHuddle),
        CallSignal::Moment(_)
        | CallSignal::Captions(_)
        | CallSignal::Audio(_)
        | CallSignal::Video(_)
        | CallSignal::ClockOnly => None,
    };
    Ok(CallRef {
        trace: TraceKey::new(trace),
        call_id: fields.text(names::CALL_ID)?.map(CallLogId::new),
        platform: named.or(implied),
    })
}

fn global_signal(fields: &Fields<'_>) -> Result<Option<GlobalSignal>, LineError> {
    Ok(match fields.line {
        names::EXTENSION_CONNECTION => {
            let link = if fields.required_flag(names::EXTENSION_IS_CONNECTED)? {
                ExtensionLink::Connected
            } else {
                ExtensionLink::Disconnected
            };
            Some(GlobalSignal::Extension(link))
        }
        names::HOST_SUSPENDED => {
            let asleep_ms = fields.required(
                names::HOST_SUSPENDED_MS,
                fields.count(names::HOST_SUSPENDED_MS)?,
            )?;
            let asleep = SignedDuration::from_millis(i64::try_from(asleep_ms).unwrap_or(i64::MAX));
            Some(GlobalSignal::HostSuspended { asleep })
        }
        _call_line => None,
    })
}

fn call_signal(fields: &Fields<'_>, at: Timestamp) -> Result<Option<CallSignal>, LineError> {
    if let Some(moment) = call_moment(fields.line) {
        return Ok(Some(CallSignal::Moment(moment)));
    }
    if let Some(signal) = caption_line(fields, at)? {
        return Ok(Some(signal));
    }
    if let Some(signal) = audio_line(fields)? {
        return Ok(Some(signal));
    }
    if let Some(signal) = video_line(fields)? {
        return Ok(Some(signal));
    }
    helper_line(fields)
}

fn call_moment(line: &str) -> Option<CallMoment> {
    Some(match line {
        names::CALL_STARTED => CallMoment::Started,
        names::CALL_RESUMED => CallMoment::Resumed,
        names::CALL_ENDED => CallMoment::Ended,
        names::CALL_RECORDING_STOPPED => CallMoment::RecordingStopped,
        names::CALL_RECORDING_RESUMED => CallMoment::RecordingResumed,
        _other => return None,
    })
}

fn caption_line(fields: &Fields<'_>, at: Timestamp) -> Result<Option<CallSignal>, LineError> {
    Ok(Some(match fields.line {
        names::CALL_CAPTIONS => {
            let arrival = if fields.flag(names::CAPTION_IS_BACKLOG)? == Some(true) {
                CaptionArrival::Backlog
            } else {
                let at = fields.time(names::CAPTION_LAST_AT)?.unwrap_or(at);
                CaptionArrival::Live { at }
            };
            CallSignal::Captions(CaptionReport {
                count: fields.count(names::CALL_CAPTION_COUNT)?,
                arrival,
            })
        }
        names::MEET_HEALTH => CallSignal::Meet(MeetSignal::Health {
            shown: fields.code(names::MEET_CAPTIONS)?,
            source: fields.code(names::MEET_CAPTION_SOURCE)?,
            frames: fields
                .flag(names::MEET_IS_CAPTION_FRAMES_FAILING)?
                .map(|is_failing| {
                    if is_failing {
                        CaptionFrames::Failing
                    } else {
                        CaptionFrames::Decoding
                    }
                }),
        }),
        names::MEET_PORT_HELD => {
            let hold = if fields.required_flag(names::MEET_IS_PORT_HELD)? {
                PortHold::Held
            } else {
                PortHold::Dropped
            };
            CallSignal::Meet(MeetSignal::Port(hold))
        }
        names::MEET_PAGES_AWAY => {
            let pages = if fields.required_flag(names::MEET_IS_PAGES_AWAY)? {
                PagePresence::Away
            } else {
                PagePresence::Present
            };
            CallSignal::Meet(MeetSignal::Pages(pages))
        }
        names::HUDDLE_HEALTH => CallSignal::Huddle(fields.required(
            names::HUDDLE_HEALTH_FIELD,
            fields.owned_code::<crate::captions::HuddleHealth>(names::HUDDLE_HEALTH_FIELD)?,
        )?),
        _other => return Ok(None),
    }))
}

fn audio_line(fields: &Fields<'_>) -> Result<Option<CallSignal>, LineError> {
    let signal = match fields.line {
        names::AUDIO_RECORDING => AudioSignal::Recording(fields.stem()?),
        names::AUDIO_DEVICE_CHANGED => AudioSignal::DeviceChanged(fields.stem()?),
        names::AUDIO_STREAM_LOST => AudioSignal::StreamLost {
            stem: fields.stem()?,
            rebuild: fields.rebuild()?,
        },
        names::AUDIO_MIC_UNAVAILABLE => AudioSignal::MicUnavailable,
        names::AUDIO_PERMISSION => AudioSignal::Permission(fields.permission()?),
        names::AUDIO_SLEEP => AudioSignal::Slept,
        names::AUDIO_WAKE => AudioSignal::Woke,
        names::AUDIO_LEVEL => AudioSignal::Level(fields.level()?),
        names::AUDIO_GAP
        | names::AUDIO_ROTATED
        | names::AUDIO_SEGMENT_CLOSED
        | names::AUDIO_ERROR => return Ok(Some(CallSignal::ClockOnly)),
        _other => return Ok(None),
    };
    Ok(Some(CallSignal::Audio(signal)))
}

fn video_line(fields: &Fields<'_>) -> Result<Option<CallSignal>, LineError> {
    let signal = match fields.line {
        names::VIDEO_GAP => match fields.owned_code::<VideoGapCause>(names::ERROR_TYPE)? {
            Some(VideoGapCause::StreamRestart) => VideoSignal::StreamRestarted,
            Some(
                VideoGapCause::WindowHidden
                | VideoGapCause::WindowMissing
                | VideoGapCause::ProcessStalled,
            )
            | None => return Ok(Some(CallSignal::ClockOnly)),
        },
        names::VIDEO_ERROR => match fields.owned_code::<VideoErrorKind>(names::ERROR_TYPE)? {
            Some(VideoErrorKind::PermissionDenied) => VideoSignal::PermissionDenied,
            Some(
                VideoErrorKind::BadCommand
                | VideoErrorKind::SegmentStartFailed
                | VideoErrorKind::EncoderFailed
                | VideoErrorKind::WriteFailed
                | VideoErrorKind::CheckpointFailed
                | VideoErrorKind::SegmentCloseFailed
                | VideoErrorKind::StoppedByUser
                | VideoErrorKind::StreamRebuildLimit
                | VideoErrorKind::StreamStopTimedOut,
            )
            | None => return Ok(Some(CallSignal::ClockOnly)),
        },
        names::VIDEO_RECORDING => VideoSignal::Recording,
        names::VIDEO_STREAM_LOST => VideoSignal::StreamLost,
        names::VIDEO_PERMISSION => VideoSignal::Permission(fields.permission()?),
        names::VIDEO_WINDOW_CHANGED | names::VIDEO_SEGMENT_CLOSED => {
            return Ok(Some(CallSignal::ClockOnly));
        }
        _other => return Ok(None),
    };
    Ok(Some(CallSignal::Video(signal)))
}

/// Reads the audio outage reports and the video track's lifecycle failures. The audio
/// helper's own lifecycle lines say nothing the outage reports do not.
fn helper_line(fields: &Fields<'_>) -> Result<Option<CallSignal>, LineError> {
    match fields.line {
        names::AUDIO_DOWN => {
            let since = fields.required(
                names::AUDIO_OUTAGE_SINCE,
                fields.time(names::AUDIO_OUTAGE_SINCE)?,
            )?;
            Ok(Some(CallSignal::Audio(AudioSignal::HelperDown { since })))
        }
        names::AUDIO_BACK => Ok(Some(CallSignal::Audio(AudioSignal::HelperBack(
            fields.required(
                names::AUDIO_OUTAGE_END,
                fields.owned_code::<AudioOutageEnd>(names::AUDIO_OUTAGE_END)?,
            )?,
        )))),
        names::HELPER_FAILED | names::START_FAILED => {
            if fields.text(names::LIFECYCLE_NAME)? != Some(names::LIFECYCLE_VIDEO_TRACK) {
                return Ok(None);
            }
            let restarts = match fields.text(names::LIFECYCLE_TO)? {
                Some(names::STATE_RESTARTING) => Restarts::Retrying,
                Some(names::STATE_FAILED) => Restarts::Exhausted,
                Some(_) | None => return Ok(None),
            };
            Ok(Some(CallSignal::Video(VideoSignal::HelperFailed(restarts))))
        }
        _other => Ok(None),
    }
}
