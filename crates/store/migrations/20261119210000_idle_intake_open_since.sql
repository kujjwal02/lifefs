-- An idle check now carries `intake_open_since`: since when the server could store lines. An
-- older check did not record it. A line was received at `last_received_at`, so the intake was
-- open then at the latest; that is the value these rows get.
UPDATE call_transitions
SET event = event || jsonb_build_object('intake_open_since', event -> 'last_received_at')
WHERE cause = 'idle_checked' AND NOT event ? 'intake_open_since';
