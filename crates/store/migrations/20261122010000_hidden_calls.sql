-- The ended calls whose meeting the user deleted (decision 65). The call lists leave them out.
-- An open call is never hidden: it records now, and the tray's Stop needs it. A call's meeting
-- has the call's source and the call id as its stream key (`calls/end.rs`).
CREATE VIEW hidden_calls AS
SELECT c.id AS call_id
FROM calls c
JOIN meetings m ON m.source_id = c.source_kind AND m.stream_key = c.id::text
JOIN meeting_deletions d ON d.meeting_id = m.id
WHERE c.state = 'ended';
