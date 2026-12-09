//! The line that numbers a call's speakers, and the pin that holds it once the owner confirms a
//! speaker of the call (decision 98). The speaker rows, the transcript labels and a forget's
//! reference all read it, so its numbers are the call's.

use jiff::Timestamp;
use lifefs_core::{CallAudioLine, CallId, ClosedSet as _, ObservationId, SourceKind};
use sqlx::{PgConnection, PgPool};

use super::{CallAudioInput, owned_diarization_lines, read_body};
use crate::{Error, Result, calls};

/// The call's diarization lines, newest received first, and the one that numbers its speakers.
#[derive(Debug)]
pub struct DiarizationLines {
    lines: Vec<CallAudioInput>,
    naming: NamingAt,
}

/// Which of the call's lines numbers its speakers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NamingAt {
    Line(usize),
    PinnedLineGone(ObservationId),
    NoLine,
}

/// The line that numbers a call's speakers, as [`DiarizationLines::naming`] reads it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Naming<'lines> {
    Line(&'lines CallAudioInput),
    /// The call is pinned (decision 98), and a call book write moved its pinned line to another
    /// call. The call has no numbering: the rule's pick would renumber confirmed speakers.
    PinnedLineGone(ObservationId),
    /// The desktop sent no diarization line for the call yet.
    NoLine,
}

impl DiarizationLines {
    #[must_use]
    pub fn lines(&self) -> &[CallAudioInput] {
        &self.lines
    }

    #[must_use]
    pub fn naming(&self) -> Naming<'_> {
        match self.naming {
            NamingAt::Line(index) => self.lines.get(index).map_or(Naming::NoLine, Naming::Line),
            NamingAt::PinnedLineGone(line) => Naming::PinnedLineGone(line),
            NamingAt::NoLine => Naming::NoLine,
        }
    }

    /// The naming line's observation; `None` with no line or a pinned line that moved away.
    #[must_use]
    pub fn naming_observation(&self) -> Option<ObservationId> {
        match self.naming() {
            Naming::Line(input) => Some(input.observation),
            Naming::PinnedLineGone(_) | Naming::NoLine => None,
        }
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
    lines_under(connection, call, pin).await
}

async fn lines_under(
    connection: &mut PgConnection,
    call: CallId,
    pin: NamingPin,
) -> Result<DiarizationLines> {
    let lines: Vec<CallAudioInput> = owned_diarization_lines(connection, call)
        .await?
        .into_iter()
        .map(|owned| CallAudioInput {
            observation: ObservationId::from_uuid(owned.observation),
            capture_started_at: owned.capture_started_at,
            line: owned.line,
        })
        .collect();
    let position = naming_position(
        lines
            .iter()
            .map(|input| (input.observation, &input.line, input.capture_started_at)),
        pin,
    );
    let naming = match (position, pin) {
        (Some(index), NamingPin::Open | NamingPin::Pinned(_)) => NamingAt::Line(index),
        (None, NamingPin::Pinned(line)) => NamingAt::PinnedLineGone(line),
        (None, NamingPin::Open) => NamingAt::NoLine,
    };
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

/// Whether the naming line a confirmation was made on is still the call's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NamingCheck {
    /// The shown line is the call's naming line, now pinned.
    Holds,
    /// The call's naming line is another line, or none: the owner saw other numbers. Nothing
    /// was pinned.
    Changed,
}

/// Which naming line a pin must find.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Expected {
    /// The line the owner's panel showed; `None` when it showed none.
    Shown(Option<ObservationId>),
    /// The backfill pins whatever line the rule picks.
    RulesPick,
}

/// Pins the call's naming line when the owner confirms a speaker, in the caller's transaction,
/// when `shown`, the naming line the owner's panel listed, is still the call's naming line.
/// An open call takes the call book lock, so no move changes its lines between the read and the
/// pin; the caller takes this before any speaker row. A pinned call keeps its line and takes no
/// lock. A call with no diarization line stays open.
///
/// # Errors
/// [`crate::Error::Corrupt`] for a stored line that does not parse, or
/// [`crate::Error::Database`].
pub async fn pin_naming_line_in(
    connection: &mut PgConnection,
    call: CallId,
    shown: Option<ObservationId>,
) -> Result<NamingCheck> {
    pin_in(
        connection,
        call,
        PinCause::OwnerConfirmed,
        Expected::Shown(shown),
    )
    .await
}

async fn pin_in(
    connection: &mut PgConnection,
    call: CallId,
    cause: PinCause,
    expected: Expected,
) -> Result<NamingCheck> {
    let before = match naming_pin_in(connection, call).await? {
        pinned @ NamingPin::Pinned(_) => pinned,
        NamingPin::Open => {
            calls::lock(connection).await?;
            naming_pin_in(connection, call).await?
        }
    };
    let naming = lines_under(connection, call, before)
        .await?
        .naming_observation();
    match expected {
        Expected::Shown(shown) if shown != naming => return Ok(NamingCheck::Changed),
        Expected::Shown(_) | Expected::RulesPick => {}
    }
    match (before, before.step(naming)) {
        (NamingPin::Open, NamingPin::Pinned(line)) => {
            // Under the lock with the pin read again, a row here is a broken invariant.
            sqlx::query!(
                "INSERT INTO call_naming_pins (call_id, observation_id, cause) VALUES ($1, $2, $3)",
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
    Ok(NamingCheck::Holds)
}

/// A call the backfill left open because one of its stored lines does not parse.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnreadablePinLine {
    pub call: CallId,
    /// The call audio lines of the call's key that do not parse. Empty when the bad value is
    /// not a line body, such as a stored time.
    pub observations: Vec<ObservationId>,
}

/// Pins every call with a confirmed speaker and no pin, each in its own transaction. The store
/// runs it after its migrations, before any intake. It pins the rule's pick at that moment: the
/// line the confirmations were made on, unless a line arrived after them. A confirmed call with
/// no diarization line stays open and is tried again at the next start. A call with a stored
/// line that does not parse stays open and is returned, so one bad line never stops the server
/// start; its reads keep failing until the line is fixed.
///
/// # Errors
/// [`crate::Error::Database`].
pub(crate) async fn pin_confirmed_calls(pool: &PgPool) -> Result<Vec<UnreadablePinLine>> {
    let unpinned = sqlx::query_scalar!(
        "SELECT DISTINCT s.call_id FROM speakers s
         WHERE s.identity = 'confirmed'
           AND NOT EXISTS (SELECT 1 FROM call_naming_pins p WHERE p.call_id = s.call_id)",
    )
    .fetch_all(pool)
    .await?;
    let mut unreadable = Vec::new();
    for call in unpinned.into_iter().map(CallId::from_uuid) {
        let mut transaction = pool.begin().await?;
        match pin_in(
            &mut transaction,
            call,
            PinCause::Backfill,
            Expected::RulesPick,
        )
        .await
        {
            Ok(NamingCheck::Holds | NamingCheck::Changed) => transaction.commit().await?,
            Err(Error::Corrupt { .. } | Error::UnknownLineType(_)) => {
                transaction.rollback().await?;
                unreadable.push(UnreadablePinLine {
                    call,
                    observations: unreadable_lines(pool, call).await?,
                });
            }
            Err(error) => return Err(error),
        }
    }
    Ok(unreadable)
}

/// The call audio observations of the call's key whose body does not parse.
async fn unreadable_lines(pool: &PgPool, call: CallId) -> Result<Vec<ObservationId>> {
    let rows = sqlx::query!(
        "SELECT o.id, o.raw FROM observations o JOIN calls c ON o.stream_key = c.meeting_key
         WHERE c.id = $1 AND o.source_id = $2",
        call.as_uuid(),
        SourceKind::CallAudio.as_str(),
    )
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .filter(|row| read_body(&row.raw).is_err())
        .map(|row| ObservationId::from_uuid(row.id))
        .collect())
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
        | CallAudioLine::LanguageCheckComplete { .. }
        | CallAudioLine::MediaFinalized { .. }
        | CallAudioLine::MediaArchived { .. }
        | CallAudioLine::MediaPurged { .. }
        | CallAudioLine::MediaFinalizeFailed { .. }
        | CallAudioLine::MediaPurgeKept { .. }
        | CallAudioLine::MediaRestored { .. }
        | CallAudioLine::MediaErased { .. }
        | CallAudioLine::MediaFragments { .. } => false,
    };
    // A line no closed capture holds sorts after every capture.
    let capture_order = |started_at: Option<Timestamp>| (started_at.is_none(), started_at);
    let mut line_count = 0;
    let mut best: Option<(usize, Option<Timestamp>)> = None;
    let lines = lines.into_iter();
    match pin {
        NamingPin::Pinned(pinned) => {
            return lines
                .enumerate()
                .find_map(|(index, (observation, _, _))| (observation == pinned).then_some(index));
        }
        NamingPin::Open => {}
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
