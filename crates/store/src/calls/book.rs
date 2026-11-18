//! Which call a new line belongs to, and which events it sends there.
//!
//! - A linked session's line goes to its call.
//! - An unlinked session's `Opened` line joins the newest call with its meeting key while that
//!   call is open, rejoins it within `REJOIN_WINDOW` after its end, and opens a new call when
//!   `step` refuses the rejoin (window closed, or the user stopped the call).
//! - An unlinked session whose first stored line is not `Opened` opens a call keyed by the
//!   session itself, since the line carries no meeting key.

use lifefs_core::{Call, CallEvent, CallSignal, ObservationId, PipelineVersion};
use sqlx::PgConnection;

use super::row::{self, CallRow};
use super::{CallIntake, CallLine, reopens_on_line};
use crate::{NewObservation, Result};

pub(super) async fn route(
    connection: &mut PgConnection,
    new: &NewObservation,
    intake: &CallIntake,
    observation: ObservationId,
    version: &PipelineVersion,
) -> Result<()> {
    let linked = row::linked(connection, new.source_kind, &new.stream_key).await?;
    let (call_row, mut current) = if let Some(linked) = linked {
        let current = linked.call()?;
        (linked, current)
    } else {
        let (joined, current) = join_or_open(connection, new, intake, observation, version).await?;
        let call = joined.call_id();
        row::link_session(connection, new.source_kind, &new.stream_key, call).await?;
        (joined, current)
    };
    for event in events_for(&current, intake) {
        let moved = row::apply(
            connection,
            &call_row,
            &current,
            &event,
            Some(observation),
            version,
        )
        .await?;
        match moved {
            Ok(next) => current = next,
            // A late line, such as a caption stored after `left`, moves nothing.
            Err(_refused) => break,
        }
    }
    Ok(())
}

async fn join_or_open(
    connection: &mut PgConnection,
    new: &NewObservation,
    intake: &CallIntake,
    observation: ObservationId,
    version: &PipelineVersion,
) -> Result<(CallRow, Call)> {
    let CallLine::Opened { meeting_key, title } = &intake.line else {
        return opened(
            row::insert(
                connection,
                new.source_kind,
                &new.stream_key,
                None,
                intake.at,
            )
            .await?,
        );
    };
    let source = new.source_kind;
    if let Some(latest) = row::latest_for_key(connection, source, meeting_key).await? {
        let current = latest.call()?;
        if !matches!(current, Call::Ended { .. }) {
            return Ok((latest, current));
        }
        let rejoin = CallEvent::Rejoined { at: intake.at };
        let rejoined = row::apply(
            connection,
            &latest,
            &current,
            &rejoin,
            Some(observation),
            version,
        )
        .await?;
        if let Ok(reopened) = rejoined {
            return Ok((latest, reopened));
        }
    }
    opened(row::insert(connection, source, meeting_key, title.as_deref(), intake.at).await?)
}

fn opened(row: CallRow) -> Result<(CallRow, Call)> {
    let current = row.call()?;
    Ok((row, current))
}

/// The events one line sends to its call. A heard line on a call the app ended (idle, restart)
/// first rejoins it: the source was still on the call.
fn events_for(current: &Call, intake: &CallIntake) -> Vec<CallEvent> {
    let at = intake.at;
    let event = match &intake.line {
        CallLine::Opened { .. } => CallEvent::Heard {
            signal: CallSignal::Health,
            at,
        },
        CallLine::Heard(signal) => CallEvent::Heard {
            signal: *signal,
            at,
        },
        CallLine::PauseRequested => CallEvent::PauseRequested { at },
        CallLine::ResumeRequested => CallEvent::ResumeRequested { at },
        CallLine::SourceEnded(reason) => CallEvent::SourceEnded {
            reason: *reason,
            at,
        },
        CallLine::UserStopped => CallEvent::UserStopped { at },
        CallLine::Unrecognised => return Vec::new(),
    };
    let is_app_ended = matches!(current, Call::Ended { reason, .. } if reopens_on_line(*reason));
    if is_app_ended && matches!(event, CallEvent::Heard { .. }) {
        vec![CallEvent::Rejoined { at }, event]
    } else {
        vec![event]
    }
}
