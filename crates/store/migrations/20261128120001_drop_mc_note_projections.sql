-- lifefs never writes, moves or deletes mc's notes (decision 101), so nothing reads mc's note
-- hashes or deleted-note paths any more: the purge that used them is gone. The tables, and the
-- import ledger's records and conflicts for them, go.
DROP TABLE projection_sections;
DROP TABLE projections;
DROP TABLE projection_tombstones;

DELETE FROM import_conflicts WHERE namespace IN ('projection', 'tombstone');
DELETE FROM import_records WHERE record_kind IN ('projection', 'tombstone');

ALTER TABLE import_records DROP CONSTRAINT import_records_record_kind_check;
ALTER TABLE import_records ADD CONSTRAINT import_records_record_kind_check CHECK (record_kind IN (
  'meet-line', 'huddle-line', 'calendar-match-observation',
  'legacy-meeting', 'calendar-match', 'extraction', 'transcript', 'note-transcription',
  'stt-cache-entry', 'media-index', 'secret'
));
