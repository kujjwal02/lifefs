//! Joins a session to its call from the outbox, for a session whose `call_started` an earlier
//! host process stored. After a port reconnect the new host has no joins, and without them the
//! call's sessions are empty, so the extension is told to want no video and no caption or health
//! line is logged. The stream key of an outbox row is the session id, so the stored
//! `call_started` names the meeting.

use jiff::Timestamp;
use lifefs_outbox::{MarkKinds, Outbox, OutboxError};
use lifefs_source_meet::{CallEvent, read_lines};

use crate::meet_lines::MeetLines;

/// The wire name of the `call_started` event kind.
const CALL_STARTED_KIND: &str = "call_started";

/// Joins `session_id` to its call when `lines` does not know it yet.
///
/// # Errors
///
/// Returns the outbox error of the read.
pub(crate) fn join_from_outbox(
    outbox: &Outbox,
    lines: &mut MeetLines,
    session_id: &str,
) -> Result<(), OutboxError> {
    if lines.knows_session(session_id) {
        return Ok(());
    }
    let rows = outbox.meet_session_marks_until(
        session_id,
        Timestamp::MAX,
        MarkKinds {
            marks: &[CALL_STARTED_KIND],
            timed: &[],
        },
    )?;
    let meeting_code = rows
        .iter()
        // One line the parser cannot read must not hide the others.
        .filter_map(|row| read_lines(&[row.body.as_bytes()]).ok())
        .flatten()
        .find_map(|line| {
            if let CallEvent::CallStarted { meeting_code, .. } = line.event {
                Some(meeting_code).filter(|code| !code.is_empty())
            } else {
                None
            }
        });
    match meeting_code {
        Some(code) => lines.note_call_started(session_id, &code),
        None => lines.note_session_without_code(session_id),
    }
    Ok(())
}
