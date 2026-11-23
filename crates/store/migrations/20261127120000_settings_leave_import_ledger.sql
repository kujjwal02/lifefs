-- Settings no longer pass the import ledger: the settings service merges mc's settings into the
-- stored ones field by field (decision 100). The ledger rows and conflicts earlier imports kept
-- for them describe nothing now, so they go.
DELETE FROM import_conflicts WHERE namespace = 'settings';
DELETE FROM import_records WHERE record_kind = 'settings';

ALTER TABLE import_records DROP CONSTRAINT import_records_record_kind_check;
ALTER TABLE import_records ADD CONSTRAINT import_records_record_kind_check CHECK (record_kind IN (
  'meet-line', 'huddle-line', 'calendar-match-observation',
  'legacy-meeting', 'calendar-match', 'extraction', 'transcript', 'stt-cache-entry',
  'media-index', 'projection', 'tombstone', 'secret'
));
