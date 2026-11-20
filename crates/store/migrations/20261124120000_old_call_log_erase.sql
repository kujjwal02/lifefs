-- Decision 96: the meeting purge erases an imported meeting's raw call log from the old
-- meeting-capture app's data folder. Every imported input is a Meet or huddle log since the
-- transcriptonic kind was dropped. The desktop deletes the file and reports it; this is when the
-- report arrived. A meeting purge waits while it is NULL. The column is the purge's quick check;
-- the transition row below records the same report.
ALTER TABLE legacy_mc_meetings ADD COLUMN input_erased_at timestamptz;

-- The report is a transition of the meeting's erasure that keeps it at content_erased.
ALTER TABLE meeting_erasure_transitions DROP CONSTRAINT meeting_erasure_transitions_event_check;
ALTER TABLE meeting_erasure_transitions ADD CONSTRAINT meeting_erasure_transitions_event_check
  CHECK (event IN (
    'deleted', 'restored', 'content_erased', 'media_erased', 'no_media', 'old_call_log_erased'));
ALTER TABLE meeting_erasure_transitions DROP CONSTRAINT meeting_erasure_transitions_event_state;
ALTER TABLE meeting_erasure_transitions ADD CONSTRAINT meeting_erasure_transitions_event_state
  CHECK ((event, to_state) IN (
    ('deleted', 'hidden'), ('restored', 'shown'), ('content_erased', 'content_erased'),
    ('media_erased', 'purged'), ('no_media', 'purged'),
    ('old_call_log_erased', 'content_erased')));
