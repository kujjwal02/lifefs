//! The rule that picks a call's naming line among its diarization lines, and the pin that
//! holds it once the owner confirms a speaker of the call (decision 98).

use jiff::Timestamp;
use lifefs_core::{CallAudioLine, CallId, ObservationId};
use sqlx::PgConnection;

use super::{CallAudioInput, diarization_lines};
use crate::{Result, calls};

/// Whether a call's naming line is still the rule's pick or held by the owner's confirmation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NamingPin {
    /// No speaker of the call is confirmed yet, or the call was confirmed before pins existed
    /// and has not been read since: the rule picks the line.
    Open,
    /// The line that numbered the call's speakers when the owner first confirmed one. A later
    /// or earlier line still feeds the transcript, and its speakers map onto these numbers by
    /// voice.
    Pinned(ObservationId),
}

impl NamingPin {
    /// The pin after the owner confirms a speaker, with `naming` the line the rule picks now.
    /// A pinned call keeps its line. A call with no diarization line stays open.
    #[must_use]
    pub const fn on_confirmation(self, naming: Option<ObservationId>) -> Self {
        match (self, naming) {
            (Self::Pinned(line), _) | (Self::Open, Some(line)) => Self::Pinned(line),
            (Self::Open, None) => Self::Open,
        }
    }
}

/// The call's naming pin.
///
/// # Errors
/// [`crate::Error::Database`].
pub async fn naming_pin_in(connection: &mut PgConnection, call: CallId) -> Result<NamingPin> {
    let pinned = sqlx::query_scalar!(
        "SELECT observation_id FROM call_naming_pins WHERE call_id = $1",
        call.as_uuid(),
    )
    .fetch_optional(&mut *connection)
    .await?;
    Ok(pinned.map_or(NamingPin::Open, |line| {
        NamingPin::Pinned(ObservationId::from_uuid(line))
    }))
}

/// Pins the call's naming line, in the caller's transaction, when the owner confirms a speaker.
/// It takes the call book lock, so no move changes the call's lines between the read and the
/// pin. A call pinned before keeps its line.
///
/// # Errors
/// [`crate::Error::Corrupt`] for a stored line that does not parse, or
/// [`crate::Error::Database`].
pub async fn pin_naming_line_in(connection: &mut PgConnection, call: CallId) -> Result<NamingPin> {
    calls::lock(connection).await?;
    let before = naming_pin_in(connection, call).await?;
    let lines = diarization_lines(connection, call).await?;
    let naming = naming_line(&lines, before).map(|input| input.observation);
    let after = before.on_confirmation(naming);
    match (before, after) {
        (NamingPin::Open, NamingPin::Pinned(line)) => {
            sqlx::query!(
                "INSERT INTO call_naming_pins (call_id, observation_id) VALUES ($1, $2)
                 ON CONFLICT (call_id) DO NOTHING",
                call.as_uuid(),
                line.as_uuid(),
            )
            .execute(&mut *connection)
            .await?;
        }
        (NamingPin::Open | NamingPin::Pinned(_), NamingPin::Open)
        | (NamingPin::Pinned(_), NamingPin::Pinned(_)) => {}
    }
    Ok(after)
}

/// The line that numbers a call's speakers, of `lines` newest first. A pinned call's line is
/// its pinned line while the call owns it. Otherwise, of the lines that still hold a voice
/// vector, the newest of the earliest capture; else the newest line. The owner's
/// confirmations sit on its numbers, so a rejoin's later capture never takes it over: its
/// speakers map onto these numbers by voice. A forget, or the strip of decision 89, can leave a
/// line with no vector; its numbers name nobody the owner confirmed, and no forget could find a
/// voice by them. The speaker rows, the labels and the forget's reference all read this line.
#[must_use]
pub fn naming_line(lines: &[CallAudioInput], pin: NamingPin) -> Option<&CallAudioInput> {
    naming_position(
        lines
            .iter()
            .map(|input| (input.observation, &input.line, input.capture_started_at)),
        pin,
    )
    .and_then(|index| lines.get(index))
}

/// The position in `lines`, newest first, each with its observation and the start of the
/// capture that holds it, of the line [`naming_line`] picks.
pub(crate) fn naming_position<'line>(
    lines: impl IntoIterator<Item = (ObservationId, &'line CallAudioLine, Option<Timestamp>)>,
    pin: NamingPin,
) -> Option<usize> {
    let holds_vector = |line: &CallAudioLine| match line {
        CallAudioLine::Diarization { voices, .. } => !voices.is_empty(),
        CallAudioLine::CaptureStarted { .. }
        | CallAudioLine::CaptureEnded { .. }
        | CallAudioLine::TranscriptWindow { .. }
        | CallAudioLine::TranscriptsComplete { .. }
        | CallAudioLine::MediaFinalized { .. }
        | CallAudioLine::MediaArchived { .. }
        | CallAudioLine::MediaPurged { .. }
        | CallAudioLine::MediaFinalizeFailed { .. }
        | CallAudioLine::MediaPurgeKept { .. }
        | CallAudioLine::MediaRestored { .. }
        | CallAudioLine::MediaErased { .. } => false,
    };
    // A line no closed capture holds sorts after every capture.
    let capture_order = |started_at: Option<Timestamp>| (started_at.is_none(), started_at);
    let mut line_count = 0;
    let mut best: Option<(usize, Option<Timestamp>)> = None;
    for (index, (observation, line, capture_started_at)) in lines.into_iter().enumerate() {
        line_count = index + 1;
        match pin {
            NamingPin::Pinned(pinned) if pinned == observation => return Some(index),
            NamingPin::Pinned(_) | NamingPin::Open => {}
        }
        if !holds_vector(line) {
            continue;
        }
        // Only an earlier capture replaces the best, so the newest line of a capture stays.
        match best {
            Some((_, best_capture))
                if capture_order(best_capture) <= capture_order(capture_started_at) => {}
            Some(_) | None => best = Some((index, capture_started_at)),
        }
    }
    best.map(|(index, _)| index)
        .or_else(|| (line_count > 0).then_some(0))
}
