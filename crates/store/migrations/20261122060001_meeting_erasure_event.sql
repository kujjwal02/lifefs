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
