-- Decision 96: the meeting purge erases an imported meeting's raw call log from the old
-- meeting-capture app's data folder. The desktop deletes the file and reports it; this is when
-- the report arrived. A meeting purge waits while it is NULL. Only Meet and huddle logs are
-- erased this way.
ALTER TABLE legacy_mc_meetings ADD COLUMN input_erased_at timestamptz;
ALTER TABLE legacy_mc_meetings ADD CONSTRAINT legacy_mc_meetings_erased_log_only
  CHECK (input_erased_at IS NULL OR input_kind IN ('browser-call-log', 'slack-huddle-log'));
