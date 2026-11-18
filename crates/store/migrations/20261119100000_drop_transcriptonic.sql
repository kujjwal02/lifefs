-- TranscripTonic is not a lifefs source. The phase 1 migrations listed it before it was removed,
-- and an applied migration is never edited, so the four checks are replaced here. The statements
-- fail if a row still holds a removed value, which keeps the change visible.
ALTER TABLE observations DROP CONSTRAINT observations_source_kind_check;
ALTER TABLE observations ADD CONSTRAINT observations_source_kind_check
  CHECK (source_kind IN ('meet', 'slack-huddle', 'mc-legacy'));

ALTER TABLE meetings DROP CONSTRAINT meetings_source_kind_check;
ALTER TABLE meetings ADD CONSTRAINT meetings_source_kind_check
  CHECK (source_kind IN ('meet', 'slack-huddle', 'mc-legacy'));

ALTER TABLE import_records DROP CONSTRAINT import_records_record_kind_check;
ALTER TABLE import_records ADD CONSTRAINT import_records_record_kind_check CHECK (record_kind IN (
  'meet-line', 'huddle-line', 'calendar-match-observation',
  'legacy-meeting', 'calendar-match', 'extraction', 'stt-cache-entry', 'media-index',
  'projection', 'tombstone', 'settings', 'secret'
));

ALTER TABLE legacy_mc_meetings DROP CONSTRAINT legacy_mc_meetings_input_kind_check;
ALTER TABLE legacy_mc_meetings ADD CONSTRAINT legacy_mc_meetings_input_kind_check
  CHECK (input_kind IN ('browser-call-log', 'slack-huddle-log'));
