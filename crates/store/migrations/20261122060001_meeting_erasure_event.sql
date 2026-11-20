-- Each step of a meeting's `MeetingErasure` records the event that caused it, so a purged
-- meeting tells a media erase from a call with no media. Rows written before this column get the
-- event their states imply; a purge then reads `media_erased`.
ALTER TABLE meeting_erasure_transitions
  ADD COLUMN event text CHECK (
    event IN ('deleted', 'restored', 'content_erased', 'media_erased', 'no_media'));

UPDATE meeting_erasure_transitions SET event = CASE
  WHEN to_state = 'hidden' THEN 'deleted'
  WHEN to_state = 'shown' THEN 'restored'
  WHEN to_state = 'content_erased' THEN 'content_erased'
  ELSE 'media_erased'
END;

ALTER TABLE meeting_erasure_transitions ALTER COLUMN event SET NOT NULL;

-- Each event leads to one state.
ALTER TABLE meeting_erasure_transitions ADD CONSTRAINT meeting_erasure_transitions_event_state
  CHECK ((event, to_state) IN (
    ('deleted', 'hidden'), ('restored', 'shown'), ('content_erased', 'content_erased'),
    ('media_erased', 'purged'), ('no_media', 'purged')));

-- When the purge last took up the meeting's step. The purge takes the longest-waiting steps
-- first, so a step that fails on every sweep never holds back the others.
ALTER TABLE meeting_deletions ADD COLUMN step_tried_at timestamptz;
