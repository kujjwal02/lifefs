//! Joins a session to its call from the outbox, for a session whose `call_started` an earlier
//! host process judged. After a port reconnect the new host has no joins, and without them the
//! call's sessions are empty, so the extension is told to want no video and no caption or health
//! line is logged. The session judgement keeps the meeting code for `JUDGED_STARTS_SPAN`, longer
//! than sent outbox rows stay.

use lifefs_outbox::{Outbox, OutboxError};

use crate::meet_lines::MeetLines;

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
    let meeting_code = outbox.session_meeting_code(session_id)?;
    match meeting_code {
        Some(code) => lines.note_call_started(session_id, &code),
        None => lines.note_session_without_code(session_id),
    }
    Ok(())
}
