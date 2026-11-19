-- Which call each Meet or huddle line belongs to. A session's lines can span two calls: a line
-- that arrives after its call ended for good opens a new call and moves the session there, while
-- the earlier lines stay in the input of the call they reached.
CREATE TABLE call_lines (
  id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  observation_id uuid NOT NULL UNIQUE REFERENCES observations (id),
  call_id uuid NOT NULL REFERENCES calls (id)
);

CREATE INDEX call_lines_call ON call_lines (call_id, id);

INSERT INTO call_lines (observation_id, call_id)
SELECT o.id, s.call_id
FROM call_sessions s
JOIN observations o ON o.source_id = s.source_kind AND o.stream_key = s.stream_key
ORDER BY o.received_at, o.id;

-- Whether the session's source still holds its call. With two tabs on one meeting, one tab's end
-- ends the call only when no other session is attached and heard of lately.
ALTER TABLE call_sessions
  ADD COLUMN state text NOT NULL DEFAULT 'attached' CHECK (state IN ('attached', 'ended'));

UPDATE call_sessions s SET state = 'ended' FROM calls c WHERE c.id = s.call_id AND c.state = 'ended';
