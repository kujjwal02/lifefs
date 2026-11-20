-- core's JobEvent::OutputStale: a finished render runs again on the same revision when the
-- meeting's title changes after it.
ALTER TABLE job_transitions DROP CONSTRAINT job_transitions_cause_check;
ALTER TABLE job_transitions ADD CONSTRAINT job_transitions_cause_check CHECK (cause IN (
  'lease_taken', 'lease_renewed', 'lease_expired', 'step_succeeded', 'step_failed',
  'retry_due', 'input_revised', 'pipeline_deployed', 'output_stale', 'user_acted',
  'manual_retry', 'cancel_requested'
));
