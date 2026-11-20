-- A session's state holds its end: `attached` with no end, or `ended` with its reason and time
-- (core's `CallSession`). Rows written before this held an end on an attached session (a
-- session silent through a drop, or one a later line attached again) and `ended` with no end
-- (sessions of calls that ended before ends were stored). Each moves to the state its lines say.

-- An `ended` session with no end of its own takes its call's end.
UPDATE call_sessions s
SET end_reason = c.call ->> 'reason', ended_at = (c.call ->> 'ended_at')::timestamptz
FROM calls c
WHERE c.id = s.call_id AND s.state = 'ended' AND s.end_reason IS NULL AND c.state = 'ended';

UPDATE call_sessions SET state = 'attached' WHERE state = 'ended' AND end_reason IS NULL;

-- A drop end with a later line of its session: the session came back, so it is attached.
UPDATE call_sessions s
SET state = 'attached', end_reason = NULL, ended_at = NULL
WHERE s.end_reason IN ('page_unload', 'idle')
  AND EXISTS (SELECT 1 FROM observations o
              WHERE o.source_id = s.source_kind AND o.stream_key = s.stream_key
                AND o.observed_at > s.ended_at);

-- Every other end stands. A line after a deliberate end is one the tab sent before it heard of
-- the end.
UPDATE call_sessions SET state = 'ended' WHERE end_reason IS NOT NULL;

ALTER TABLE call_sessions
  ADD CONSTRAINT call_sessions_state_holds_end CHECK ((state = 'ended') = (end_reason IS NOT NULL));
