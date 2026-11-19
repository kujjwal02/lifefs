-- The name of the call's folder on the Mac: one path component, from the media_finalized line.
-- Null for a record whose line did not carry it.
ALTER TABLE call_media ADD COLUMN call_folder text CHECK (call_folder <> '');

CREATE INDEX call_media_by_folder ON call_media (call_folder, media_at DESC)
  WHERE call_folder IS NOT NULL;

-- A media_archived or media_purged line names its record by key and capture end, so the pair
-- names one record.
CREATE UNIQUE INDEX call_media_one_per_capture ON call_media (call_key, media_at);
