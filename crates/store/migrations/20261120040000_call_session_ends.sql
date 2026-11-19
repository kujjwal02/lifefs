-- Each session's own end, by capture time, so the call's end is the newest one when its last
-- session ends, and a sibling that died unseen cannot turn a deliberate end into a drop. Null
-- while the session is attached. `idle` is the end of a session silent through a drop its call
-- rejoined from.
ALTER TABLE call_sessions
  ADD COLUMN end_reason text CHECK (end_reason IN (
    'left', 'tab_closed', 'kicked', 'page_unload', 'window_closed', 'user_stopped', 'idle'
  )),
  ADD COLUMN ended_at timestamptz,
  ADD CONSTRAINT call_sessions_end_whole CHECK ((end_reason IS NULL) = (ended_at IS NULL));

-- A new session that finds an open call silent past the idle limit ends it first.
ALTER TABLE call_transitions DROP CONSTRAINT call_transitions_cause_check;
ALTER TABLE call_transitions ADD CONSTRAINT call_transitions_cause_check CHECK (cause IN (
  'heard', 'pause_requested', 'resume_requested', 'source_ended', 'idle_checked',
  'user_stopped', 'app_restarted', 'rejoined', 'session_started_after_silence'
));
