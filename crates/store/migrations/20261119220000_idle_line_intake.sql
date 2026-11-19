-- An idle check now carries `intake`, core's LineIntake, in place of `intake_open_since`: the
-- intake can also be shut by a paused source. A stored check ended its call, so its intake was
-- open; the stored time becomes `open_since`.
UPDATE call_transitions
SET event = (event - 'intake_open_since')
  || jsonb_build_object(
    'intake',
    jsonb_build_object('intake', 'open_since', 'since', event -> 'intake_open_since')
  )
WHERE cause = 'idle_checked' AND event ? 'intake_open_since';
