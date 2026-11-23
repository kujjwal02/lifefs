//! A content line said after a user Stop keeps its arrival and loses its body (decision 101).
//! The body is chosen before the observation is inserted, so the offered bytes never reach a
//! row, the write-ahead log or the search index. `book.rs` then routes the stored line; the
//! rule here is its path to a stopped call's record, and the route fails a line that reaches
//! that record with the offered body.

use std::borrow::Cow;

use lifefs_core::{Call, CallEndReason, CallSession, LineClass, LineContent, WithheldLine};
use sqlx::PgConnection;

use super::{CallIntake, row, sessions};
use crate::{NewObservation, Result};

/// The body a new line is stored with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum LineBody {
    /// The bytes the source sent.
    Offered,
    /// A [`WithheldLine`]: the line was said after a user Stop and joins the record only.
    Withheld,
}

/// The body `new` is stored with. A content line of a session whose call the user stopped,
/// said after the Stop, is withheld when the route adds it to the call's record only: a signal
/// line, or speech, a start or a heartbeat of a session that ended. A session with no end opens
/// a new call with its line (decision 55), so that line keeps its body.
pub(super) async fn line_body(
    connection: &mut PgConnection,
    new: &NewObservation,
    intake: &CallIntake,
) -> Result<LineBody> {
    if intake.line.content() == LineContent::LifeOnly {
        return Ok(LineBody::Offered);
    }
    let Some(linked) = row::linked(connection, new.source_kind, &new.stream_key).await? else {
        return Ok(LineBody::Offered);
    };
    let ended_at = match linked.call()? {
        Call::Ended {
            reason: CallEndReason::UserStopped,
            ended_at,
        } => ended_at,
        Call::Ended { .. }
        | Call::Detected { .. }
        | Call::Recording { .. }
        | Call::Paused { .. } => {
            return Ok(LineBody::Offered);
        }
    };
    if intake.at <= ended_at {
        return Ok(LineBody::Offered);
    }
    match intake.line.class() {
        LineClass::Signal => Ok(LineBody::Withheld),
        LineClass::Speech | LineClass::SessionStart | LineClass::Alive => {
            let session = sessions::session(connection, new.source_kind, &new.stream_key).await?;
            match session.after_line(&intake.line, intake.at) {
                CallSession::Ended { .. } => Ok(LineBody::Withheld),
                CallSession::Attached => Ok(LineBody::Offered),
            }
        }
        LineClass::Resume | LineClass::End => Ok(LineBody::Offered),
    }
}

/// `new` with the body `body` says, for the insert.
pub(super) fn stored<'new>(
    new: &'new NewObservation,
    intake: &CallIntake,
    body: LineBody,
) -> Result<Cow<'new, NewObservation>> {
    match body {
        LineBody::Offered => Ok(Cow::Borrowed(new)),
        LineBody::Withheld => Ok(Cow::Owned(NewObservation {
            raw: serde_json::to_vec(&WithheldLine::AfterUserStop { at: intake.at })?,
            ..new.clone()
        })),
    }
}
