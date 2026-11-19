-- A line the call's note must not use: said after the user stopped the call, from a session that
-- did not resume. It joins the call's record only.
ALTER TABLE call_lines ADD COLUMN is_input boolean NOT NULL DEFAULT true;

-- `has_other_live_session` and the idle sweep read a session's newest receive time.
CREATE INDEX observations_stream_received ON observations (source_id, stream_key, received_at);

-- The earlier build ended open Meet calls with `app_restarted` at each server start. Core no
-- longer has that end, so the stored rows read as `idle`, the nearest end: no line had
-- reached the call.
UPDATE calls
SET call = jsonb_set(call, '{reason}', '"idle"')
WHERE call ->> 'state' = 'ended' AND call ->> 'reason' = 'app_restarted';

UPDATE call_transitions
SET cause = 'idle_checked',
    event = jsonb_build_object('event', 'idle_checked', 'at', event -> 'at',
                               'last_received_at', event -> 'at')
WHERE cause = 'app_restarted';
