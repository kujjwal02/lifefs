-- lifefs never deletes a file in the old meeting-capture app's data folder (decision 103), so the
-- purge no longer lists an imported meeting's raw call log or waits for the desktop's report.
-- The report column and the transition event go. A meeting held at content_erased by a missing
-- report moves on at the next sweep.
DELETE FROM meeting_erasure_transitions WHERE event = 'old_call_log_erased';

ALTER TABLE meeting_erasure_transitions DROP CONSTRAINT meeting_erasure_transitions_event_state;
ALTER TABLE meeting_erasure_transitions ADD CONSTRAINT meeting_erasure_transitions_event_state
  CHECK ((event, to_state) IN (
    ('deleted', 'hidden'), ('restored', 'shown'), ('content_erased', 'content_erased'),
    ('media_erased', 'purged'), ('no_media', 'purged')));
ALTER TABLE meeting_erasure_transitions DROP CONSTRAINT meeting_erasure_transitions_event_check;
ALTER TABLE meeting_erasure_transitions ADD CONSTRAINT meeting_erasure_transitions_event_check
  CHECK (event IN ('deleted', 'restored', 'content_erased', 'media_erased', 'no_media'));

ALTER TABLE legacy_mc_meetings DROP COLUMN input_erased_at;
