//! The line that numbers a call's speakers, and the pin that holds it once the owner confirms a
//! speaker of the call (decision 98). The speaker rows, the transcript labels and a forget's
//! reference all read it, so its numbers are the call's.

use jiff::Timestamp;
use lifefs_core::{CallAudioLine, CallId, ObservationId};
use sqlx::{PgConnection, PgPool};

use super::{CallAudioInput, owned_diarization_lines};
use crate::{Result, calls};

/// The call's diarization lines, newest received first, and the one that numbers its speakers.
#[derive(Debug, Clone, PartialEq)]
pub struct DiarizationLines {
    pub lines: Vec<CallAudioInput>,
    naming: Option<usize>,
}

impl DiarizationLines {
    /// The line that numbers the call's speakers. `None` when the call has no line, or its
    /// pinned line moved to another call.
    #[must_use]
    pub fn naming(&self) -> Option<&CallAudioInput> {
        self.naming.and_then(|index| self.lines.get(index))
    }
}

/// Whether a call's naming line is still the rule's pick or held by the owner's confirmation.
/// The state is a `call_naming_pins` row: none is `Open`, and a row is never updated or
/// deleted, so a pinned call never opens again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum NamingPin {
    /// No speaker of the call is confirmed yet, or a confirmation found no diarization line.
    Open,
    /// The line that numbered the call's speakers when the owner first confirmed one.
    Pinned(ObservationId),
}

/// Why a call's naming line was pinned. Stored as `call_naming_pins.cause`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PinCause {
    /// The owner confirmed a speaker of the call.
    OwnerConfirmed,
    /// The owner confirmed a speaker before pins existed; the store pinned the call at start.
    Backfill,
}

impl PinCause {
    const fn as_str(self) -> &'static str {
        match self {
            Self::OwnerConfirmed => "owner_confirmed",
            Self::Backfill => "backfill",
        }
    }
}

impl NamingPin {
    /// The pin after a confirmation, with `naming` the line the rule picks now. A pinned call
    /// keeps its line. A call with no diarization line stays open.
    const fn step(self, naming: Option<ObservationId>) -> Self {
        match (self, naming) {
            (Self::Pinned(line), _) | (Self::Open, Some(line)) => Self::Pinned(line),
            (Self::Open, None) => Self::Open,
        }
    }
}

/// The call's diarization lines and its naming line, under its pin.
///
/// # Errors
/// [`crate::Error::Corrupt`] for a stored body that is no call audio line, or
/// [`crate::Error::Database`].
pub async fn diarization_lines(
    connection: &mut PgConnection,
    call: CallId,
) -> Result<DiarizationLines> {
    let pin = naming_pin_in(connection, call).await?;
    let lines: Vec<CallAudioInput> = owned_diarization_lines(connection, call)
        .await?
        .into_iter()
        .map(|owned| CallAudioInput {
            observation: ObservationId::from_uuid(owned.observation),
            capture_started_at: owned.capture_started_at,
            line: owned.line,
        })
        .collect();
    let naming = naming_position(
        lines
            .iter()
            .map(|input| (input.observation, &input.line, input.capture_started_at)),
        pin,
    );
    Ok(DiarizationLines { lines, naming })
}

pub(crate) async fn naming_pin_in(
    connection: &mut PgConnection,
    call: CallId,
) -> Result<NamingPin> {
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

/// Pins the call's naming line when the owner confirms a speaker, in the caller's transaction.
/// Call it before any other write of the confirmation: it takes the call book lock, which every
/// path takes before it touches speakers or voices, and no move changes the call's lines between
/// the read and the pin. A pinned call keeps its line and takes no lock.
///
/// # Errors
/// [`crate::Error::Corrupt`] for a stored line that does not parse, or
/// [`crate::Error::Database`].
pub async fn pin_naming_line_in(connection: &mut PgConnection, call: CallId) -> Result<()> {
    pin_in(connection, call, PinCause::OwnerConfirmed).await
}

async fn pin_in(connection: &mut PgConnection, call: CallId, cause: PinCause) -> Result<()> {
    match naming_pin_in(connection, call).await? {
        NamingPin::Pinned(_) => return Ok(()),
        NamingPin::Open => {}
    }
    calls::lock(connection).await?;
    let before = naming_pin_in(connection, call).await?;
    let naming = diarization_lines(connection, call)
        .await?
        .naming()
        .map(|input| input.observation);
    match (before, before.step(naming)) {
        (NamingPin::Open, NamingPin::Pinned(line)) => {
            sqlx::query!(
                "INSERT INTO call_naming_pins (call_id, observation_id, cause) VALUES ($1, $2, $3)
                 ON CONFLICT (call_id) DO NOTHING",
                call.as_uuid(),
                line.as_uuid(),
                cause.as_str(),
            )
            .execute(&mut *connection)
            .await?;
        }
        (NamingPin::Open | NamingPin::Pinned(_), NamingPin::Open)
        | (NamingPin::Pinned(_), NamingPin::Pinned(_)) => {}
    }
    Ok(())
}

/// Pins every call with a confirmed speaker and no pin, each in its own transaction. The store
/// runs it after its migrations, before any intake, so a call confirmed before pins existed is
/// pinned on the line its confirmations were made on. Returns how many calls it pinned.
///
/// # Errors
/// As [`pin_naming_line_in`].
pub(crate) async fn pin_confirmed_calls(pool: &PgPool) -> Result<u64> {
    let unpinned = sqlx::query_scalar!(
        "SELECT DISTINCT s.call_id FROM speakers s
         WHERE s.identity = 'confirmed'
           AND NOT EXISTS (SELECT 1 FROM call_naming_pins p WHERE p.call_id = s.call_id)",
    )
    .fetch_all(pool)
    .await?;
    let mut pinned = 0_u64;
    for call in unpinned {
        let mut transaction = pool.begin().await?;
        pin_in(
            &mut transaction,
            CallId::from_uuid(call),
            PinCause::Backfill,
        )
        .await?;
        transaction.commit().await?;
        pinned += 1;
    }
    Ok(pinned)
}

/// The position in `lines`, newest first, each with its observation and the start of the
/// capture that holds it, of the line that numbers the call's speakers. A pinned call's line is
/// its pinned line. A pinned line the call no longer owns, moved by a call book write, leaves
/// the call with no naming line: the rule's pick would renumber the confirmed speakers.
/// Otherwise, of the lines that still hold a voice vector, the newest of the earliest capture;
/// else the newest line. A forget, or the strip of decision 89, can leave a line with no
/// vector; its numbers name nobody the owner confirmed, and no forget could find a voice by
/// them.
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
    let lines = lines.into_iter();
    if let NamingPin::Pinned(pinned) = pin {
        return lines
            .enumerate()
            .find_map(|(index, (observation, _, _))| (observation == pinned).then_some(index));
    }
    for (index, (_, line, capture_started_at)) in lines.enumerate() {
        line_count = index + 1;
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
