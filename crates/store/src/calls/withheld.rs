//! A content line said after a user Stop keeps its arrival and loses its body (decision 101).
//! The body is chosen before the observation is inserted, so the offered bytes never reach a
//! row, the write-ahead log or the search index. `book.rs` then routes the stored line. Both
//! take the path from `late_route.rs`, and the route fails a line that reaches a stopped call's
//! record with the offered body, or any other path with the withheld one.

use std::borrow::Cow;

use lifefs_core::{Call, CallEndReason, LineContent, WithheldLine};
use sqlx::PgConnection;

use super::late_route::{AfterDeliberate, LateRoute, after_deliberate_end, late_route};
use super::{CallIntake, row, sessions};
use crate::observations::SearchText;
use crate::{Error, NewObservation, Result};

/// The body a new line is stored with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum LineBody {
    /// The bytes the source sent.
    Offered,
    /// A [`WithheldLine`]: the line was said after a user Stop and joins the record only.
    Withheld,
}

impl LineBody {
    /// A withheld body holds no text worth finding.
    pub(super) const fn search_text(self) -> SearchText {
        match self {
            Self::Offered => SearchText::Indexed,
            Self::Withheld => SearchText::NotIndexed,
        }
    }
}

/// The body `new` is stored with. A content line of a session whose call the user stopped is
/// withheld when its late route adds it to the call's record only. A session with no end opens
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
    match late_route(
        CallEndReason::UserStopped,
        ended_at,
        intake.line.class(),
        intake.at,
    ) {
        LateRoute::Record => Ok(LineBody::Withheld),
        LateRoute::AfterDeliberateEnd => {
            let session = sessions::session(connection, new.source_kind, &new.stream_key).await?;
            match after_deliberate_end(session.after_line(&intake.line, intake.at)) {
                AfterDeliberate::Record => Ok(LineBody::Withheld),
                AfterDeliberate::OpenNew => Ok(LineBody::Offered),
            }
        }
        LateRoute::End(_) | LateRoute::SaidBefore | LateRoute::AfterEnd => Ok(LineBody::Offered),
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

/// Fails a withheld line on a path that keeps a line's body: the withheld rule and the route
/// disagree, and the line would lose what was said before the Stop.
pub(super) fn offered_only(body: LineBody) -> Result<()> {
    match body {
        LineBody::Offered => Ok(()),
        LineBody::Withheld => Err(Error::Corrupt {
            field: "withheld line body",
        }),
    }
}
