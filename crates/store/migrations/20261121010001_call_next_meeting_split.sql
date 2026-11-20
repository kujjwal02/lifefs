-- A deliberate end that arrived late splits the next meeting's sessions off the call, and the
-- call's transitions record it.
ALTER TABLE call_transitions DROP CONSTRAINT call_transitions_cause_check;
ALTER TABLE call_transitions ADD CONSTRAINT call_transitions_cause_check CHECK (cause IN (
  'heard', 'pause_requested', 'resume_requested', 'source_ended', 'idle_checked',
  'user_stopped', 'app_restarted', 'rejoined', 'session_started_after_silence',
  'next_meeting_split'
));
